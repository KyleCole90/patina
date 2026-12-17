//! Worker groups configured by delayed_jobs.yml. The Rust-only queue stays
//! separate so custom Rails queues always use the registered-tag filter.
use super::Result;
use canvas_core::yaml::Value;
use canvas_jobs::{
    queue::{RUST_QUEUE, priority},
    ruby::CANVAS_QUEUE,
};
use std::{
    env, fs,
    path::{Path, PathBuf},
};
#[derive(Clone)]
pub struct Worker {
    pub queue: String,
    pub min: i32,
    pub max: i32,
}
pub struct Pool {
    pub workers: Vec<Worker>,
    pub audit: bool,
}
impl Pool {
    pub fn load(config: Option<&Path>, local: bool) -> Result<Self> {
        let default =
            PathBuf::from(env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into())).join("config/delayed_jobs.yml");
        let raw = match fs::read_to_string(config.unwrap_or(&default)) {
            Ok(raw) => raw,
            Err(e) if config.is_none() && e.kind() == std::io::ErrorKind::NotFound => String::from("--- {}"),
            Err(e) => return Err(e.into()),
        };
        let environment =
            env::var("RAILS_ENV").unwrap_or_else(|_| if local { "test".into() } else { "production".into() });
        Self::parse(&raw, &environment)
    }
    fn parse(raw: &str, environment: &str) -> Result<Self> {
        let yaml = canvas_core::yaml::decode(raw).map_err(|e| e.ruby_message())?;
        let config = yaml.get(environment).or_else(|| yaml.get("default")).unwrap_or(&yaml);
        if config.as_hash().is_none() {
            return Err("expected worker configuration mapping".into());
        }
        let audit = match config.get("disable_periodic_jobs") {
            None => true,
            Some(value) => !value.as_bool().ok_or("invalid disable_periodic_jobs")?,
        };
        let mut workers = vec![];
        let implicit = [Value::Hash(vec![])];
        let groups = match config.get("workers") {
            None => &implicit[..],
            Some(v) => v.as_array().ok_or("expected list of worker groups")?,
        };
        for group in groups {
            if group.as_hash().is_none() {
                return Err("expected worker group mapping".into());
            }
            if group.get("periodic").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let queue = match group.get("queue") {
                None => CANVAS_QUEUE,
                Some(q) => q.as_str().filter(|s| !s.is_empty()).ok_or("invalid queue name")?,
            };
            let integer = |key: &str, default: i32| -> Result<i32> {
                match group.get(key) {
                    None => Ok(default),
                    Some(v) => Ok(i32::try_from(v.as_i64().ok_or_else(|| format!("invalid {key}"))?)?),
                }
            };
            let min = integer("min_priority", priority::MIN)?;
            let max = integer("max_priority", priority::MAX)?;
            let count = usize::try_from(integer("workers", 1)?)?;
            if min > max {
                return Err("invalid worker priority range".into());
            }
            workers.try_reserve(count)?;
            workers.extend(std::iter::repeat_n(
                Worker {
                    queue: queue.into(),
                    min,
                    max,
                },
                count,
            ));
        }
        if !workers.iter().any(|w| w.queue == RUST_QUEUE) {
            workers.push(Worker {
                queue: RUST_QUEUE.into(),
                min: priority::MIN,
                max: priority::MAX,
            });
        }
        Ok(Self { workers, audit })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worker_groups() {
        let raw = "production:\n  workers:\n    - queue: fast\n      workers: 2\n      max_priority: 10\n    - queue: slow\n      min_priority: 20\n  disable_periodic_jobs: true\ndefault:\n  workers:\n    - queue: canvas_queue\n";
        let pool = Pool::parse(raw, "production").unwrap();
        assert!(!pool.audit);
        assert_eq!(pool.workers.len(), 4);
        assert_eq!(pool.workers[1].max, 10);
        assert_eq!(pool.workers[2].min, 20);
        assert_eq!(pool.workers[3].queue, RUST_QUEUE);
        let fallback = Pool::parse(raw, "test").unwrap();
        assert!(fallback.audit);
        assert_eq!(fallback.workers.len(), 2);
        assert!(Pool::parse("workers: [{workers: -1}]", "test").is_err());
        assert!(Pool::parse("workers: [{min_priority: 10, max_priority: 3}]", "test").is_err());
    }
}
