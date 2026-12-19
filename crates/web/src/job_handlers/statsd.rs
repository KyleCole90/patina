//! `InstStatsd` as Canvas boots it (`config/initializers/inst_statsd.rb`):
//! the environment's `config/statsd.yml` section, else Consul's
//! `private/statsd.yml`, validated and merged over the `INST_STATSD_*` /
//! `INST_DOG_TAGS` environment settings. Resolved once at boot, like
//! `to_prepare`; a Consul error with no failsafe file fails the boot.
//! Packets follow `InstStatsd::Statsd`: statsd-ruby without `dog_tags`,
//! dogstatsd-ruby with them.
use canvas_web_core::{api::outgoing_mail, dynamic_settings, routes::auth::otp_mail::config_file};
use std::collections::BTreeSet;
use std::sync::OnceLock;
use yaml_rust2::{Yaml, YamlLoader};

const VALID_SETTINGS: &[&str] = &[
    "host",
    "port",
    "namespace",
    "append_hostname",
    "mask",
    "negative_mask",
    "batch_size",
    "batch_byte_size",
    "dog_tags",
    "socket_path",
];

/// `InstStatsd.settings` after `validate_settings`: the merged hash's keys,
/// plus the values `InstStatsd::Statsd.instance` reads.
#[derive(Default)]
pub(crate) struct Settings {
    keys: BTreeSet<String>,
    host: Option<String>,
    port: Option<String>,
    namespace: Option<String>,
    append_hostname: bool,
    dog_tags: Vec<(String, String)>,
    socket_path: Option<String>,
}

static SETTINGS: OnceLock<Option<Settings>> = OnceLock::new();

/// Boot step: Rails raises from `to_prepare` on an invalid key, bad
/// `INST_DOG_TAGS` JSON, or a Consul failure with no `statsd.yml.cached`.
pub async fn init() -> Result<(), String> {
    if SETTINGS.get().is_none() {
        let s = load().await.map_err(|e| format!("statsd: {e}"))?;
        let _ = SETTINGS.set(s);
    }
    Ok(())
}

/// `InstStatsd.settings.presence`.
pub(crate) async fn settings() -> Option<&'static Settings> {
    if SETTINGS.get().is_none() {
        let s = load().await.unwrap_or_else(|e| {
            tracing::warn!("statsd: {e}");
            None
        });
        let _ = SETTINGS.set(s);
    }
    SETTINGS.get()?.as_ref()
}

async fn load() -> Result<Option<Settings>, String> {
    let file = match config_file("statsd") {
        Some(file) => Some(file),
        None => {
            let raw = dynamic_settings::find(None)
                .tree("private")
                .failsafe_cache()
                .fetch(None, outgoing_mail::rails_env() == "test", "statsd.yml", None)
                .await
                .map_err(|e| e.0)?;
            raw.and_then(|r| YamlLoader::load_from_str(&r).ok()?.into_iter().next())
        }
    };
    let mut s = env_settings(|k| std::env::var(k).ok())?;
    if let Some(Yaml::Hash(h)) = file {
        for (k, v) in h {
            let key = scalar(&k).unwrap_or_default();
            if !VALID_SETTINGS.contains(&key.as_str()) {
                return Err(format!("Invalid key: {key}"));
            }
            match key.as_str() {
                "host" => s.host = scalar(&v),
                "port" => s.port = scalar(&v),
                "namespace" => s.namespace = scalar(&v),
                "append_hostname" => s.append_hostname = !matches!(v, Yaml::Null | Yaml::Boolean(false)),
                "socket_path" => s.socket_path = scalar(&v),
                "dog_tags" => {
                    s.dog_tags = match &v {
                        Yaml::Hash(t) => t
                            .iter()
                            .map(|(k, v)| (scalar(k).unwrap_or_default(), scalar(v).unwrap_or_default()))
                            .collect(),
                        _ => Vec::new(),
                    }
                }
                _ => {}
            }
            s.keys.insert(key);
        }
    }
    Ok((!s.keys.is_empty()).then_some(s))
}

/// `InstStatsd.env_settings`: empty unless a host or dog tags are set.
fn env_settings(env: impl Fn(&str) -> Option<String>) -> Result<Settings, String> {
    let mut s = Settings::default();
    let dog_tags = match env("INST_DOG_TAGS") {
        Some(raw) => {
            let v: serde_json::Value = serde_json::from_str(&raw).map_err(|e| format!("INST_DOG_TAGS: {e}"))?;
            let pairs: Vec<(String, String)> = match v {
                serde_json::Value::Object(m) => m.into_iter().map(|(k, v)| (k, json_to_s(&v))).collect(),
                serde_json::Value::Array(a) => a
                    .iter()
                    .filter_map(|p| Some((json_to_s(p.get(0)?), json_to_s(p.get(1)?))))
                    .collect(),
                _ => return Err("INST_DOG_TAGS: not a hash".into()),
            };
            Some(pairs)
        }
        None => None,
    };
    s.host = env("INST_STATSD_HOST");
    if s.host.is_none() && dog_tags.is_none() {
        return Ok(s);
    }
    for k in ["host", "port", "namespace", "append_hostname"] {
        if env(&format!("INST_STATSD_{}", k.to_uppercase())).is_some() {
            s.keys.insert(k.into());
        }
    }
    s.port = env("INST_STATSD_PORT");
    s.namespace = env("INST_STATSD_NAMESPACE");
    if let Some(v) = env("INST_STATSD_APPEND_HOSTNAME") {
        s.append_hostname = match v.as_str() {
            "true" | "True" => true,
            "false" | "False" => false,
            _ => {
                return Err(format!(
                    "append_hostname must be a boolean, or the string representation of a boolean, got: {v}"
                ));
            }
        };
    }
    if let Some(tags) = dog_tags {
        s.keys.insert("dog_tags".into());
        s.dog_tags = tags;
    }
    Ok(s)
}

fn json_to_s(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn scalar(v: &Yaml) -> Option<String> {
    match v {
        Yaml::String(s) | Yaml::Real(s) => Some(s.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

/// `InstStatsd::Statsd.gauge(stat, value, short_stat:, tags:)`.
pub(crate) async fn gauge(stat: &str, value: i64, short_stat: Option<&str>, tags: &[(&str, &str)]) {
    send(stat, value, "g", short_stat, tags).await;
}

/// `InstStatsd::Statsd.timing(stat, ms, short_stat:, tags:)`.
pub(crate) async fn timing(stat: &str, ms: i64, short_stat: Option<&str>, tags: &[(&str, &str)]) {
    send(stat, ms, "ms", short_stat, tags).await;
}

/// `InstStatsd::Statsd.distributed_increment(stat, short_stat:, tags:)`.
/// Both branches apply `stat_name_for` (and, with dog tags, the host tag)
/// twice, as the gem does.
pub(crate) async fn distributed_increment(stat: &str, short_stat: Option<&str>, tags: &[(&str, &str)]) {
    let Some(s) = settings().await else { return };
    let metric = stat_name_for(s, stat);
    if s.keys.contains("dog_tags") {
        let tags = datadog_tags(s, prepare_datadog_tags(s, tags));
        let name = stat_name_for(s, short_stat.unwrap_or(&metric));
        emit_datadog(s, &name, 1, "d", tags).await;
    } else if s.host.is_some() {
        emit_statsd(s, &stat_name_for(s, &metric), 1, "c").await;
    }
}

async fn send(stat: &str, value: i64, kind: &str, short_stat: Option<&str>, tags: &[(&str, &str)]) {
    let Some(s) = settings().await else { return };
    let name = stat_name_for(s, stat);
    if s.keys.contains("dog_tags") {
        let tags = prepare_datadog_tags(s, tags);
        emit_datadog(s, short_stat.unwrap_or(&name), value, kind, tags).await;
    } else if s.host.is_some() {
        emit_statsd(s, &name, value, kind).await;
    }
}

fn stat_name_for(s: &Settings, metric: &str) -> String {
    if s.append_hostname { format!("{metric}.{}", hostname()) } else { metric.to_owned() }
}

fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: buf is writable for its full length.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let name = if rc == 0 { String::from_utf8_lossy(&buf[..end]).into_owned() } else { String::new() };
    name.split('.').next().unwrap_or_default().to_owned()
}

/// `prepare_datadog_tags(hash)`: message tags, then the dog tags, as
/// `name:value`, then `host:` unless the hostname is appended. Callers'
/// tag keys are symbols and dog tag keys strings, so `merge!` never
/// replaces one.
fn prepare_datadog_tags(s: &Settings, tags: &[(&str, &str)]) -> Vec<String> {
    let message = tags.iter().map(|(k, v)| format!("{k}:{v}"));
    let dog = s.dog_tags.iter().map(|(k, v)| format!("{k}:{v}"));
    datadog_tags(s, message.chain(dog).collect())
}

/// `prepare_datadog_tags(array)`: the list as is, plus `host:`.
fn datadog_tags(s: &Settings, mut tags: Vec<String>) -> Vec<String> {
    if !s.append_hostname {
        tags.push("host:".into());
    }
    tags
}

/// statsd-ruby's `send_stats`, one UDP datagram.
async fn emit_statsd(s: &Settings, stat: &str, value: i64, kind: &str) {
    let Some(host) = s.host.as_deref() else { return };
    let prefix = s.namespace.as_deref().map(|n| format!("{n}.")).unwrap_or_default();
    let stat = stat.replace("::", ".").replace([':', '|', '@'], "_");
    let port = s.port.as_deref().and_then(|p| p.parse().ok()).unwrap_or(8125);
    send_udp(host, port, &format!("{prefix}{stat}:{value}|{kind}")).await;
}

/// dogstatsd-ruby's `StatSerializer#format`: global tags from `DD_*`, the
/// message tags, then the origin fields.
async fn emit_datadog(s: &Settings, stat: &str, value: i64, kind: &str, tags: Vec<String>) {
    let prefix = s.namespace.as_deref().map(|n| format!("{n}.")).unwrap_or_default();
    let name = if stat.contains("::") {
        stat.replace("::", ".").replace([':', '|', '@'], "_")
    } else {
        stat.replace([':', '|', '@'], "_")
    };
    let escape = |t: &str| t.replace(['|', ','], "");
    let mut list: Vec<String> = dd_global_tags().iter().map(|t| escape(t)).collect();
    list.extend(tags.iter().map(|t| escape(t)));
    let tags = if list.is_empty() { String::new() } else { format!("|#{}", list.join(",")) };
    let packet = format!("{prefix}{name}:{value}|{kind}{tags}{}", origin_fields());
    match s.socket_path.as_deref() {
        Some(path) => {
            if let Ok(sock) = tokio::net::UnixDatagram::unbound() {
                let _ = sock.send_to(packet.as_bytes(), path).await;
            }
        }
        None => {
            let host = s.host.as_deref().unwrap_or("localhost");
            let port = s.port.as_deref().and_then(|p| p.parse().ok()).unwrap_or(8125);
            send_udp(host, port, &packet).await;
        }
    }
}

async fn send_udp(host: &str, port: u16, packet: &str) {
    if let Ok(sock) = tokio::net::UdpSocket::bind("0.0.0.0:0").await {
        let _ = sock.send_to(packet.as_bytes(), (host, port)).await;
    }
}

/// `TagSerializer#default_tags`: `DD_TAGS`, then entity id, env, service, version.
fn dd_global_tags() -> Vec<String> {
    let mut tags: Vec<(String, Option<String>)> = Vec::new();
    let mut put = |k: String, v: Option<String>| match tags.iter_mut().find(|(tk, _)| *tk == k) {
        Some(e) => e.1 = v,
        None => tags.push((k, v)),
    };
    if let Ok(dd) = std::env::var("DD_TAGS") {
        for t in dd.split(',') {
            let mut parts: Vec<&str> = t.split(':').collect();
            while parts.len() > 1 && parts.last() == Some(&"") {
                parts.pop();
            }
            match parts.as_slice() {
                [k] => put(k.to_string(), None),
                [k, v] => put(k.to_string(), Some(v.to_string())),
                _ => {}
            }
        }
    }
    for (env, k) in [
        ("DD_ENTITY_ID", "dd.internal.entity_id"),
        ("DD_ENV", "env"),
        ("DD_SERVICE", "service"),
        ("DD_VERSION", "version"),
    ] {
        if let Ok(v) = std::env::var(env) {
            put(k.into(), Some(v));
        }
    }
    tags.into_iter().map(|(k, v)| v.map_or(k.clone(), |v| format!("{k}:{v}"))).collect()
}

/// `FieldSerializer#format`: `|c:` container id, `|e:` external data,
/// `|card:` cardinality, when origin detection is on.
fn origin_fields() -> &'static str {
    static FIELDS: OnceLock<String> = OnceLock::new();
    FIELDS.get_or_init(|| {
        let mut out = String::new();
        let enabled = std::env::var("DD_ORIGIN_DETECTION_ENABLED")
            .map_or(true, |v| !["0", "f", "false"].contains(&v.to_lowercase().as_str()));
        if enabled {
            if let Some(id) = container_id() {
                out.push_str(&format!("|c:{id}"));
            }
            if let Ok(ext) = std::env::var("DD_EXTERNAL_ENV") {
                out.push_str(&format!("|e:{}", ext.chars().filter(|c| !c.is_control()).collect::<String>()));
            }
        }
        let card = std::env::var("DD_CARDINALITY").or_else(|_| std::env::var("DATADOG_CARDINALITY"));
        if let Ok(card) = card
            && ["none", "low", "orchestrator", "high"].contains(&card.as_str())
        {
            out.push_str(&format!("|card:{card}"));
        }
        out
    })
}

/// `get_container_id`: `/proc/self/cgroup`, then `/proc/self/mountinfo`,
/// then the cgroup node's inode outside the host cgroup namespace.
fn container_id() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok();
    let id_re = regex::Regex::new(
        r"([0-9a-f]{8}[-_][0-9a-f]{4}[-_][0-9a-f]{4}[-_][0-9a-f]{4}[-_][0-9a-f]{12}|[0-9a-f]{64}|[0-9a-f]{32}-\d+)(?:\.scope)?$",
    )
    .ok()?;
    let line_re = regex::Regex::new(r"^\d+:[^:]*:(.+)$").ok()?;
    if let Some(text) = &cgroup {
        for line in text.lines() {
            if let Some(m) = line_re.captures(line).and_then(|c| id_re.captures(&c[1]).map(|i| i[1].to_owned())) {
                return Some(m);
            }
        }
    }
    if let Ok(info) = std::fs::read_to_string("/proc/self/mountinfo") {
        let c64 = regex::Regex::new(r"\A[0-9a-f]{64}\z").ok()?;
        let task = regex::Regex::new(r"\A[0-9a-f]{32}-\d+\z").ok()?;
        let uuid = regex::Regex::new(r"\A[0-9a-f]{8}(-[0-9a-f]{4}){4}\z").ok()?;
        for line in info.lines() {
            let split: Vec<&str> = line.split_whitespace().collect();
            for mnt in [split.get(3), split.get(4)].into_iter().flatten() {
                let parts: Vec<&str> = mnt.trim().split('/').filter(|p| !p.is_empty()).collect();
                if parts.last() != Some(&"hostname") {
                    continue;
                }
                let (mut id, mut group) = (None, None);
                for (i, part) in parts.iter().enumerate() {
                    if (part.len() == 64 && c64.is_match(part))
                        || (part.len() > 32 && task.is_match(part))
                        || uuid.is_match(part)
                    {
                        group = i.checked_sub(1).map(|g| parts[g]);
                        id = Some(part.to_string());
                    }
                }
                if let Some(id) = id
                    && group != Some("sandboxes")
                {
                    return Some(id);
                }
            }
        }
    }
    if std::fs::metadata("/proc/self/ns/cgroup").is_ok_and(|m| m.ino() == 0xEFFF_FFFB) {
        return None;
    }
    let text = cgroup?;
    let mut nodes: Vec<(&str, &str)> = Vec::new();
    for line in text.lines() {
        let t: Vec<&str> = line.split(':').collect();
        if t.len() == 3 && (t[1] == "memory" || t[1].is_empty()) {
            nodes.retain(|(c, _)| *c != t[1]);
            nodes.push((t[1], t[2]));
        }
    }
    for controller in ["memory", ""] {
        let Some((_, path)) = nodes.iter().find(|(c, _)| *c == controller) else { continue };
        let segs = ["/sys/fs/cgroup", controller.trim(), path.trim_start_matches('/')];
        let p: Vec<&str> = segs.into_iter().filter(|s| !s.is_empty()).collect();
        if let Ok(m) = std::fs::metadata(p.join("/")) {
            return Some(format!("in-{}", m.ino()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
    }

    #[test]
    fn env_settings_need_a_host_or_dog_tags() {
        let s = env_settings(env(&[("INST_STATSD_PORT", "9")])).unwrap();
        assert!(s.keys.is_empty());
        let s = env_settings(env(&[("INST_STATSD_HOST", "h"), ("INST_STATSD_APPEND_HOSTNAME", "True")])).unwrap();
        assert!(s.append_hostname && s.keys.contains("host"));
        assert!(env_settings(env(&[("INST_STATSD_HOST", "h"), ("INST_STATSD_APPEND_HOSTNAME", "yes")])).is_err());
        let s = env_settings(env(&[("INST_DOG_TAGS", r#"{"app":"canvas","n":1}"#)])).unwrap();
        assert_eq!(s.dog_tags, vec![("app".into(), "canvas".into()), ("n".into(), "1".into())]);
    }
}
