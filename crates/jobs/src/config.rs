//! `config/delayed_jobs.yml` loader matching `Delayed::Settings.worker_config`
//! and `Delayed::Settings.apply_worker_config!` (inst-jobs 3.3.2).
//!
//! Preprocesses ERB via [`crate::erb`], decodes YAML with anchors and merge
//! keys via `canvas_core::yaml::decode`, merges top-level pool settings into
//! each worker group, and validates priorities, worker counts, work queue
//! settings, and health check configuration.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use canvas_core::yaml::Value;

use crate::erb::{self, Context};
use crate::queue::priority;
use crate::ruby::CANVAS_QUEUE;

pub const DEFAULT_CONSUL_SERVICE_NAME: &str = "inst-jobs_worker";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkQueueMode {
    InProcess,
    ParentProcess,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParentProcessConfig {
    pub server_socket_timeout: f64,
    pub prefetched_jobs_timeout: f64,
    pub client_connect_timeout: f64,
    pub server_address: String,
}

impl Default for ParentProcessConfig {
    fn default() -> Self {
        Self {
            server_socket_timeout: 10.0,
            prefetched_jobs_timeout: 30.0,
            client_connect_timeout: 2.0,
            server_address: "tmp".into(),
        }
    }
}

impl ParentProcessConfig {
    pub fn socket_path(&self, root: &Path) -> PathBuf {
        let p = Path::new(&self.server_address);
        let abs = if p.is_absolute() {
            p.to_path_buf()
        } else {
            root.join(p)
        };
        if abs.is_dir() || self.server_address == "tmp" {
            abs.join("inst-jobs.sock")
        } else {
            abs
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsulHealthCheckConfig {
    pub service_name: String,
    pub url: Option<String>,
    pub acl_token: Option<String>,
    pub check_interval: String,
    pub deregister_service_delay: String,
    pub docker: bool,
}

impl Default for ConsulHealthCheckConfig {
    fn default() -> Self {
        Self {
            service_name: DEFAULT_CONSUL_SERVICE_NAME.into(),
            url: None,
            acl_token: None,
            check_interval: "5m".into(),
            deregister_service_delay: "10m".into(),
            docker: false,
        }
    }
}

impl ConsulHealthCheckConfig {
    /// Resolve Consul base URL matching `Diplomat::Configuration.parse_consul_addr`.
    pub fn resolved_url(&self) -> String {
        let raw = self
            .url
            .clone()
            .or_else(|| env::var("CONSUL_HTTP_ADDR").ok().filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "http://localhost:8500".into());
        if raw.starts_with("http://") || raw.starts_with("https://") {
            raw
        } else {
            format!("http://{raw}")
        }
    }

    /// Resolve Consul ACL token matching `Diplomat::Configuration#initialize`.
    pub fn resolved_token(&self) -> Option<String> {
        self.acl_token
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| env::var("CONSUL_HTTP_TOKEN").ok().filter(|s| !s.is_empty()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum HealthCheckConfig {
    #[default]
    None,
    Consul(ConsulHealthCheckConfig),
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkerGroup {
    pub queue: String,
    pub workers: usize,
    pub min_priority: i32,
    pub max_priority: i32,
    pub shard: Option<i64>,
    pub worker_max_job_count: usize,
    pub worker_max_memory_usage: u64,
    pub worker_memory_high_water: u64,
    pub sleep_delay: f64,
    pub sleep_delay_stagger: f64,
    pub fetch_batch_size: usize,
    pub select_random_from_batch: bool,
    pub max_attempts: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoolConfig {
    pub workers: Vec<WorkerGroup>,
    pub disable_periodic_jobs: bool,
    pub disable_abandoned_job_cleanup: bool,
    pub disable_automatic_orphan_unlocking: bool,
    pub kill_workers_on_exit: bool,
    pub slow_exit_timeout: Duration,
    pub last_ditch_logfile: String,
    pub queue: String,
    pub max_attempts: i32,
    pub sleep_delay: f64,
    pub sleep_delay_stagger: f64,
    pub fetch_batch_size: usize,
    pub select_random_from_batch: bool,
    pub work_queue: WorkQueueMode,
    pub parent_process: ParentProcessConfig,
    pub health_check: HealthCheckConfig,
}

impl PoolConfig {
    /// Load `config/delayed_jobs.yml` (or explicit override path) using the
    /// active `RAILS_ENV` and `CANVAS_ROOT`.
    pub fn load(path: Option<&Path>, local: bool) -> Result<Self, String> {
        let root = PathBuf::from(env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()));
        let default = root.join("config/delayed_jobs.yml");
        let target = path.unwrap_or(&default);
        let raw = match fs::read_to_string(target) {
            Ok(raw) => raw,
            Err(e) if path.is_none() && e.kind() == std::io::ErrorKind::NotFound => {
                String::from("--- {}")
            }
            Err(e) => return Err(format!("read {}: {e}", target.display())),
        };
        let environment = env::var("RAILS_ENV")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| if local { "test".into() } else { "production".into() });
        let ctx = Context::from_system(&environment, &root);
        Self::parse(&raw, &environment, &ctx)
    }

    pub fn parse(raw: &str, environment: &str, ctx: &Context<'_>) -> Result<Self, String> {
        let rendered = erb::render(raw, ctx)?;
        let yaml = canvas_core::yaml::decode(&rendered).map_err(|e| e.ruby_message())?;
        let env_section = match yaml.get(environment).or_else(|| yaml.get("default")) {
            Some(v) => v,
            None => &yaml,
        };
        // Backwards compatibility: top-level array of worker groups -> `{ workers: [...] }`
        let wrapped;
        let config = if env_section.as_array().is_some() {
            wrapped = Value::Hash(vec![(Value::Str("workers".into()), env_section.clone())]);
            &wrapped
        } else {
            env_section
        };
        if config.as_hash().is_none() {
            return Err("expected worker configuration mapping".into());
        }

        let default_queue = get_opt_str(config, "queue")?
            .unwrap_or_else(|| CANVAS_QUEUE.to_string());
        if default_queue.trim().is_empty() {
            return Err("queue name can't be blank".into());
        }
        let disable_periodic_jobs = get_bool(config, "disable_periodic_jobs", false)?;
        let disable_abandoned_job_cleanup =
            get_bool(config, "disable_abandoned_job_cleanup", false)?;
        let disable_automatic_orphan_unlocking =
            get_bool(config, "disable_automatic_orphan_unlocking", false)?;
        let kill_workers_on_exit = get_bool(config, "kill_workers_on_exit", true)?;
        let slow_exit_secs = get_f64(config, "slow_exit_timeout", 20.0)?;
        if slow_exit_secs < 0.0 {
            return Err("invalid slow_exit_timeout".into());
        }
        let last_ditch_logfile = get_opt_str(config, "last_ditch_logfile")?
            .unwrap_or_else(|| "log/delayed_job.log".into());
        let max_attempts = get_i32(config, "max_attempts", 1)?;
        let sleep_delay = get_f64(config, "sleep_delay", 2.0)?;
        let sleep_delay_stagger = get_f64(config, "sleep_delay_stagger", 2.0)?;
        let fetch_batch_size = get_usize(config, "fetch_batch_size", 20)?;
        let select_random_from_batch = get_bool(config, "select_random_from_batch", false)?;

        let top_max_job_count = get_usize(config, "worker_max_job_count", 0)?;
        let top_max_mem = get_u64(config, "worker_max_memory_usage", 0)?;
        let top_high_water = get_opt_u64(config, "worker_memory_high_water")?;

        let work_queue = match get_opt_str(config, "work_queue")?.as_deref() {
            None | Some("in_process") => WorkQueueMode::InProcess,
            Some("parent_process") => WorkQueueMode::ParentProcess,
            Some(other) => return Err(format!("invalid work_queue: {other}")),
        };

        let mut parent_process = ParentProcessConfig::default();
        if let Some(v) = config.get("parent_process_client_timeout") {
            parent_process.server_socket_timeout =
                as_f64(v).ok_or("invalid parent_process_client_timeout")?;
        }
        if let Some(pp) = config.get("parent_process") {
            if pp.as_hash().is_none() {
                return Err("parent_process configuration must be a hash".into());
            }
            if let Some(v) = pp.get("server_socket_timeout") {
                parent_process.server_socket_timeout =
                    as_f64(v).ok_or("invalid parent_process.server_socket_timeout")?;
            }
            if let Some(v) = pp.get("prefetched_jobs_timeout") {
                parent_process.prefetched_jobs_timeout =
                    as_f64(v).ok_or("invalid parent_process.prefetched_jobs_timeout")?;
            }
            if let Some(v) = pp.get("client_connect_timeout") {
                parent_process.client_connect_timeout =
                    as_f64(v).ok_or("invalid parent_process.client_connect_timeout")?;
            }
            if let Some(addr) = get_opt_str(pp, "server_address")? {
                parent_process.server_address = addr;
            }
        }

        let health_check = parse_health_check(config.get("health_check"))?;

        let implicit = [Value::Hash(vec![])];
        let groups = match config.get("workers") {
            None => &implicit[..],
            Some(v) => v.as_array().ok_or("expected list of worker groups")?,
        };
        let mut workers = Vec::new();
        for group in groups {
            if group.as_hash().is_none() {
                return Err("expected worker group mapping".into());
            }
            if group.get("periodic").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let queue = get_opt_str(group, "queue")?.unwrap_or_else(|| default_queue.clone());
            if queue.trim().is_empty() {
                return Err("invalid queue name".into());
            }
            let min_priority = get_i32(group, "min_priority", priority::MIN)?;
            let max_priority = get_i32(group, "max_priority", priority::MAX)?;
            if min_priority < priority::MIN {
                return Err(format!("min_priority {min_priority} can't be less than {}", priority::MIN));
            }
            if max_priority > priority::MAX {
                return Err(format!("max_priority {max_priority} can't be greater than {}", priority::MAX));
            }
            if min_priority > max_priority {
                return Err("invalid worker priority range".into());
            }
            let count = get_usize(group, "workers", 1)?;
            let shard = group.get("shard").and_then(as_i64);
            let g_max_jobs = get_usize(group, "worker_max_job_count", top_max_job_count)?;
            let g_max_mem = get_u64(group, "worker_max_memory_usage", top_max_mem)?;
            let g_high_water = get_opt_u64(group, "worker_memory_high_water")?
                .or(top_high_water)
                .unwrap_or(g_max_mem / 2);
            let g_sleep = get_f64(group, "sleep_delay", sleep_delay)?;
            let g_stagger = get_f64(group, "sleep_delay_stagger", sleep_delay_stagger)?;
            let g_batch = get_usize(group, "fetch_batch_size", fetch_batch_size)?;
            let g_rand = get_bool(group, "select_random_from_batch", select_random_from_batch)?;
            let g_attempts = get_i32(group, "max_attempts", max_attempts)?;

            workers.push(WorkerGroup {
                queue,
                workers: count,
                min_priority,
                max_priority,
                shard,
                worker_max_job_count: g_max_jobs,
                worker_max_memory_usage: g_max_mem,
                worker_memory_high_water: g_high_water,
                sleep_delay: g_sleep,
                sleep_delay_stagger: g_stagger,
                fetch_batch_size: g_batch,
                select_random_from_batch: g_rand,
                max_attempts: g_attempts,
            });
        }

        Ok(Self {
            workers,
            disable_periodic_jobs,
            disable_abandoned_job_cleanup,
            disable_automatic_orphan_unlocking,
            kill_workers_on_exit,
            slow_exit_timeout: Duration::from_secs_f64(slow_exit_secs),
            last_ditch_logfile,
            queue: default_queue,
            max_attempts,
            sleep_delay,
            sleep_delay_stagger,
            fetch_batch_size,
            select_random_from_batch,
            work_queue,
            parent_process,
            health_check,
        })
    }

    /// Total number of worker processes configured across all groups.
    pub fn total_workers(&self) -> usize {
        self.workers.iter().map(|g| g.workers).sum()
    }
}

fn parse_health_check(val: Option<&Value>) -> Result<HealthCheckConfig, String> {
    let Some(v) = val else {
        return Ok(HealthCheckConfig::None);
    };
    if matches!(v, Value::Nil) {
        return Ok(HealthCheckConfig::None);
    }
    if v.as_hash().is_none() {
        return Err("expected health_check mapping".into());
    }
    let kind = get_opt_str(v, "type")?.unwrap_or_else(|| "none".into());
    match kind.as_str() {
        "none" => Ok(HealthCheckConfig::None),
        "consul" => {
            let mut cfg = ConsulHealthCheckConfig::default();
            if let Some(name) = get_opt_str(v, "service_name")? {
                cfg.service_name = name;
            }
            cfg.url = get_opt_str(v, "url")?;
            cfg.acl_token = get_opt_str(v, "acl_token")?;
            if let Some(interval) = get_opt_str(v, "check_interval")? {
                cfg.check_interval = interval;
            }
            if let Some(delay) = get_opt_str(v, "deregister_service_delay")? {
                cfg.deregister_service_delay = delay;
            }
            cfg.docker = get_bool(v, "docker", false)?;
            Ok(HealthCheckConfig::Consul(cfg))
        }
        other => Err(format!("Unable to build a HealthCheck for type {other}")),
    }
}

fn get_opt_str(map: &Value, key: &str) -> Result<Option<String>, String> {
    match map.get(key) {
        None | Some(Value::Nil) => Ok(None),
        Some(Value::Str(s) | Value::Symbol(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("invalid {key}")),
    }
}

fn get_bool(map: &Value, key: &str, default: bool) -> Result<bool, String> {
    match map.get(key) {
        None | Some(Value::Nil) => Ok(default),
        Some(v) => v.as_bool().ok_or_else(|| format!("invalid {key}")),
    }
}

fn as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Int(n) => Some(*n),
        Value::Str(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Int(n) => Some(*n as f64),
        Value::Float(f) => Some(*f),
        Value::Str(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn get_i32(map: &Value, key: &str, default: i32) -> Result<i32, String> {
    match map.get(key) {
        None | Some(Value::Nil) => Ok(default),
        Some(v) => i32::try_from(as_i64(v).ok_or_else(|| format!("invalid {key}"))?)
            .map_err(|_| format!("invalid {key}")),
    }
}

fn get_usize(map: &Value, key: &str, default: usize) -> Result<usize, String> {
    match map.get(key) {
        None | Some(Value::Nil) => Ok(default),
        Some(v) => usize::try_from(as_i64(v).ok_or_else(|| format!("invalid {key}"))?)
            .map_err(|_| format!("invalid {key}")),
    }
}

fn get_u64(map: &Value, key: &str, default: u64) -> Result<u64, String> {
    match map.get(key) {
        None | Some(Value::Nil) => Ok(default),
        Some(v) => u64::try_from(as_i64(v).ok_or_else(|| format!("invalid {key}"))?)
            .map_err(|_| format!("invalid {key}")),
    }
}

fn get_opt_u64(map: &Value, key: &str) -> Result<Option<u64>, String> {
    match map.get(key) {
        None | Some(Value::Nil) => Ok(None),
        Some(v) => Ok(Some(
            u64::try_from(as_i64(v).ok_or_else(|| format!("invalid {key}"))?)
                .map_err(|_| format!("invalid {key}"))?,
        )),
    }
}

fn get_f64(map: &Value, key: &str, default: f64) -> Result<f64, String> {
    match map.get(key) {
        None | Some(Value::Nil) => Ok(default),
        Some(v) => as_f64(v).ok_or_else(|| format!("invalid {key}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_erb_multi_pool_limits_consul_and_parent_process() {
        let lookup = |k: &str| match k {
            "CONSUL_URL" => Some("http://127.0.0.1:18500".into()),
            "MAX_JOBS" => Some("5".into()),
            _ => None,
        };
        let ctx = Context::with_lookup("production", ".", &lookup);
        let raw = r#"
production:
  worker_max_job_count: <%= ENV.fetch('MAX_JOBS', '20').to_i %>
  worker_max_memory_usage: 1073741824
  disable_periodic_jobs: true
  kill_workers_on_exit: false
  slow_exit_timeout: 5
  work_queue: parent_process
  parent_process:
    server_address: /tmp/dj.sock
    prefetched_jobs_timeout: 15
  health_check:
    type: consul
    service_name: canvas_jobs_test
    url: <%= ENV['CONSUL_URL'] %>
    acl_token: secret-tok
    check_interval: 30s
  workers:
    - queue: fast
      workers: 2
      max_priority: 10
    - queue: slow
      workers: 1
      min_priority: 20
      worker_max_job_count: 2
      worker_memory_high_water: 1024
    - periodic: true
"#;
        let cfg = PoolConfig::parse(raw, "production", &ctx).unwrap();
        assert!(cfg.disable_periodic_jobs);
        assert!(!cfg.kill_workers_on_exit);
        assert_eq!(cfg.slow_exit_timeout, Duration::from_secs(5));
        assert_eq!(cfg.work_queue, WorkQueueMode::ParentProcess);
        assert_eq!(cfg.parent_process.server_address, "/tmp/dj.sock");
        assert_eq!(cfg.parent_process.prefetched_jobs_timeout, 15.0);
        assert_eq!(cfg.workers.len(), 2);
        assert_eq!(cfg.total_workers(), 3);
        assert_eq!(cfg.workers[0].queue, "fast");
        assert_eq!(cfg.workers[0].workers, 2);
        assert_eq!(cfg.workers[0].max_priority, 10);
        assert_eq!(cfg.workers[0].worker_max_job_count, 5);
        assert_eq!(cfg.workers[0].worker_max_memory_usage, 1_073_741_824);
        assert_eq!(cfg.workers[0].worker_memory_high_water, 1_073_741_824 / 2);
        assert_eq!(cfg.workers[1].queue, "slow");
        assert_eq!(cfg.workers[1].min_priority, 20);
        assert_eq!(cfg.workers[1].worker_max_job_count, 2);
        assert_eq!(cfg.workers[1].worker_memory_high_water, 1024);
        assert_eq!(
            cfg.health_check,
            HealthCheckConfig::Consul(ConsulHealthCheckConfig {
                service_name: "canvas_jobs_test".into(),
                url: Some("http://127.0.0.1:18500".into()),
                acl_token: Some("secret-tok".into()),
                check_interval: "30s".into(),
                deregister_service_delay: "10m".into(),
                docker: false,
            })
        );
    }

    #[test]
    fn supports_legacy_array_format_and_rejects_invalid_values() {
        let lookup = |_: &str| None;
        let ctx = Context::with_lookup("test", ".", &lookup);
        let legacy = "test:\n  - queue: q1\n    workers: 2\n";
        let cfg = PoolConfig::parse(legacy, "test", &ctx).unwrap();
        assert_eq!(cfg.workers.len(), 1);
        assert_eq!(cfg.workers[0].queue, "q1");
        assert_eq!(cfg.workers[0].workers, 2);

        assert!(PoolConfig::parse("workers: [{workers: -1}]", "test", &ctx).is_err());
        assert!(PoolConfig::parse("workers: [{min_priority: 10, max_priority: 3}]", "test", &ctx).is_err());
        assert!(PoolConfig::parse("health_check:\n  type: unknown", "test", &ctx).is_err());
    }
}
