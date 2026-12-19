//! `Submission#get_web_snapshot`: `CutyCapt` through a screencap service or a
//! local binary, stored as the submission's attachment.
use super::super::{Call, grading::submit_homework};
use canvas_core::yaml::RubyValue as R;
use canvas_db::{files_store as files, submissions_grading as grades};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::{api::params::cgi_escape, canvas_http, dynamic_settings, file_store, routes::misc::yaml_to_json_simple};
use serde_json::{Value, json};
use std::net::IpAddr;

pub(super) const TAG: &str = "Submission#get_web_snapshot";

/// `CutyCapt.config`
#[derive(Debug, PartialEq)]
struct Config {
    path: Option<String>,
    display: Option<String>,
    delay: String,
    timeout: i64,
    lang: String,
    ip_blacklist: Vec<(IpAddr, u8)>,
    domain_blacklist: Vec<String>,
    allowed_schemes: Vec<String>,
    /// `screencap_service`'s url and key
    service: Option<(String, String)>,
}

fn ruby_s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn strings(v: &Value, default: &[&str]) -> Vec<String> {
    match v {
        Value::Array(items) => items.iter().map(ruby_s).collect(),
        Value::Null => default.iter().map(|s| s.to_string()).collect(),
        other => vec![ruby_s(other)],
    }
}

/// `IPAddr.new`: an address or a CIDR range.
fn cidr(s: &str) -> Option<(IpAddr, u8)> {
    let (ip, bits) = match s.split_once('/') {
        Some((ip, bits)) => (ip.parse::<IpAddr>().ok()?, Some(bits.parse::<u8>().ok()?)),
        None => (s.parse::<IpAddr>().ok()?, None),
    };
    let max = if ip.is_ipv4() { 32 } else { 128 };
    Some((ip, bits.unwrap_or(max).min(max)))
}

fn in_cidr(ip: IpAddr, (net, bits): (IpAddr, u8)) -> bool {
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
            u32::from(a) & mask == u32::from(b) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let mask = if bits == 0 { 0 } else { u128::MAX << (128 - bits) };
            u128::from(a) & mask == u128::from(b) & mask
        }
        _ => false,
    }
}

impl Config {
    /// `CUTYCAPT_DEFAULTS.merge(setting)`, `nil` unless a path or service is set.
    fn from(setting: &Value, credentials: Option<Value>) -> Option<Self> {
        let get = |k: &str| setting.get(k).cloned().unwrap_or(Value::Null);
        let ip_blacklist = strings(
            &get("ip_blacklist"),
            &["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.169.254", "127.0.0.0/8"],
        );
        let service = credentials.or_else(|| Some(get("screencap_service"))).filter(|v| !v.is_null() && v != &json!(false));
        let path = Some(get("path")).filter(|v| !v.is_null() && v != &json!(false)).map(|v| ruby_s(&v));
        if path.is_none() && service.is_none() {
            return None;
        }
        let timeout = get("timeout");
        Some(Self {
            path,
            display: Some(get("display")).filter(|v| !v.is_null() && v != &json!(false)).map(|v| ruby_s(&v)),
            delay: if get("delay").is_null() { "3000".into() } else { ruby_s(&get("delay")) },
            timeout: timeout.as_i64().or_else(|| timeout.as_f64().map(|f| f as i64))
                .or_else(|| timeout.as_str().map(|s| s.trim().parse().unwrap_or(0)))
                .unwrap_or(60_000),
            lang: if get("lang").is_null() { "en,*;q=0.9".into() } else { ruby_s(&get("lang")) },
            ip_blacklist: ip_blacklist.iter().filter_map(|s| cidr(s)).collect(),
            domain_blacklist: strings(&get("domain_blacklist"), &[]),
            allowed_schemes: strings(&get("allowed_schemes"), &["http", "https"]),
            service: service.map(|s| (ruby_s(&s["url"]), ruby_s(&s["key"]))),
        })
    }

    async fn load(env: &Env<'_>) -> Option<Self> {
        let consul = dynamic_settings::find(None)
            .tree("private")
            .get_failsafe(Some(env.pool), env.local, "cutycapt.yml")
            .await;
        let setting = match consul {
            Some(raw) => yaml(&raw),
            None => {
                // `ConfigFile.load("cutycapt")`
                let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
                let raw = std::fs::read_to_string(std::path::Path::new(&root).join("config/cutycapt.yml")).unwrap_or_default();
                yaml(&raw)[dynamic_settings::rails_env(env.local).as_str()].clone()
            }
        };
        let credentials = canvas_web_core::vault::credential("screencap_service", env.local)
            .ok()
            .flatten()
            .map(|y| yaml_to_json_simple(&y));
        Self::from(&setting, credentials)
    }

    /// `CutyCapt.verify_url`
    async fn verify_url(&self, url: &str) -> bool {
        let Some((scheme, rest)) = url.split_once(':') else { return false };
        if !self.allowed_schemes.iter().any(|s| s == scheme) {
            tracing::warn!("Skipping non-http[s] URL: {url}");
            return false;
        }
        let authority = rest.trim_start_matches('/').split(['/', '?', '#']).next().unwrap_or("");
        let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = if let Some(v6) = authority.strip_prefix('[') {
            v6.split(']').next().unwrap_or("")
        } else {
            authority.split(':').next().unwrap_or("")
        };
        if self.blacklisted_domain(host) {
            tracing::warn!("Skipping url because of blacklisted domain: {url}");
            return false;
        }
        let addresses: Vec<IpAddr> = match host.parse::<IpAddr>() {
            Ok(ip) => vec![ip],
            Err(_) => match tokio::net::lookup_host((host, 0)).await {
                Ok(addrs) => addrs.map(|a| a.ip()).collect(),
                Err(_) => vec![],
            },
        };
        if addresses.is_empty() {
            return false;
        }
        if addresses.iter().any(|ip| self.ip_blacklist.iter().any(|net| in_cidr(*ip, *net))) {
            tracing::warn!("Skipping url because of blacklisted IP address: {url}");
            return false;
        }
        true
    }

    /// `Resolv::DNS::Name` equality or `subdomain_of?`, case-insensitively.
    fn blacklisted_domain(&self, host: &str) -> bool {
        let labels = |s: &str| s.trim_end_matches('.').split('.').map(str::to_ascii_lowercase).collect::<Vec<_>>();
        let host = labels(host);
        self.domain_blacklist.iter().any(|d| {
            let d = labels(d);
            host.len() >= d.len() && host[host.len() - d.len()..] == d[..]
        })
    }

    /// `CutyCapt.cuty_arguments`
    fn cuty_arguments(&self, path: &str, url: &str, img_file: &str) -> Vec<String> {
        vec![
            path.to_owned(),
            format!("--url={url}"),
            format!("--out={img_file}"),
            "--out-format=png".to_owned(),
            format!("--delay={}", self.delay),
            format!("--max-wait={}", self.timeout),
            format!("--header=Accept-Language:{}", self.lang),
        ]
    }

    /// `CutyCapt.snapshot_url`: the PNG bytes, or `None` when the capture failed.
    async fn snapshot(&self, env: &Env<'_>, url: &str, img_file: &std::path::Path) -> Result<Option<Vec<u8>>, JobError> {
        if !self.verify_url(url).await {
            return Ok(None);
        }
        tracing::info!("Starting web capture of {url}");
        if let Some((service, key)) = &self.service {
            let full = format!("{service}?url={}", cgi_escape(url));
            let response = canvas_http::request_checked("GET", &full, &[("X-API-Key", key)], &[], env.local)
                .await
                .map_err(|e| JobError::new(format!("Screencap request failed: {e:?}")))?;
            if response.status != 200 {
                tracing::error!("Snapshot failed with error code {}", response.status);
                return Ok(None);
            }
            return Ok(Some(response.body));
        }
        let Some(path) = &self.path else { return Ok(None) };
        let args = self.cuty_arguments(path, url, &img_file.to_string_lossy());
        let display = self.display.clone();
        // `Timeout.timeout(0)` never times out
        let limit = (self.timeout / 1000 > 0).then(|| std::time::Duration::from_secs((self.timeout / 1000) as u64));
        let captured = tokio::task::spawn_blocking(move || {
            let mut command = std::process::Command::new(&args[0]);
            command.args(&args[1..]).stdin(std::process::Stdio::null());
            if let Some(display) = display {
                command.env("DISPLAY", display);
            }
            let Ok(mut child) = command.spawn() else { return Err("Capture failed to start") };
            let start = std::time::Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => return Ok(()),
                    Ok(Some(_)) | Err(_) => return Err("Capture failed"),
                    Ok(None) if limit.is_some_and(|l| start.elapsed() >= l) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("Capture timed out");
                    }
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                }
            }
        })
        .await
        .unwrap_or(Err("Capture failed"));
        if let Err(message) = captured {
            tracing::error!("{message}");
            let _ = std::fs::remove_file(img_file);
            return Ok(None);
        }
        let bytes = std::fs::read(img_file).map_err(|e| JobError::new(format!("Cannot read capture: {e}")))?;
        let _ = std::fs::remove_file(img_file);
        Ok(Some(bytes))
    }
}

fn yaml(raw: &str) -> Value {
    yaml_rust2::YamlLoader::load_from_str(raw)
        .ok()
        .and_then(|docs| docs.into_iter().next())
        .map_or(Value::Null, |doc| yaml_to_json_simple(&doc))
}

/// `Dir::Tmpname`'s `websnappr<date>-<pid>-<rand>.png`.
fn tempfile_name(env: &Env<'_>) -> Result<String, JobError> {
    let mut random = [0; 4];
    getrandom::fill(&mut random).map_err(|_| JobError::new("Cannot name the capture"))?;
    let mut n = u32::from_le_bytes(random);
    let mut rand = String::new();
    loop {
        rand.insert(0, char::from_digit(n % 36, 36).unwrap_or('0'));
        n /= 36;
        if n == 0 {
            break;
        }
    }
    Ok(format!("websnappr{}-{}-{rand}.png", env.now().format("%Y%m%d"), std::process::id()))
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, .. } = &call.receiver else {
        return Err(JobError::new("Expected a submission"));
    };
    let Some(config) = Config::load(env).await else { return Ok(()) };
    let pool = env.pool;
    let (url, root_account_id): (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT url, root_account_id FROM submissions WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| JobError::not_found("Submission"))?;
    let url = url.ok_or_else(|| JobError::new("bad URI(is not URI?): nil"))?;
    let name = tempfile_name(env)?;
    let bytes = config.snapshot(env, &url, &std::env::temp_dir().join(&name)).await?;
    let Some(bytes) = bytes else {
        let base = env.current_shard_id().await? * canvas_core::id::IDS_PER_SHARD;
        tracing::error!("Error capturing web snapshot for submission {}", base + id);
        return Ok(());
    };
    let attachment = store(env, *id, root_account_id.unwrap_or_default(), &name, &bytes).await?;
    // `Submission#attach_screenshot`
    let (course_id, assignment_id, state, attempt): (i64, i64, String, Option<i32>) = sqlx::query_as(
        "SELECT course_id, assignment_id, workflow_state, attempt FROM submissions WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    let manual = canvas_db::assignments_store::assignment_post_manually(pool, course_id, assignment_id).await?;
    let checkpoints = flag(env, root_account_id.unwrap_or_default(), "discussion_checkpoints").await?;
    grades::attach_screenshot(pool, *id, attachment, manual, checkpoints, &call.job_id.to_string(), env.now())
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    // `LiveEventsCallbacks.after_update` for the save
    let (after, attempt_after, kind): (String, Option<i32>, Option<String>) =
        sqlx::query_as("SELECT workflow_state, attempt, submission_type FROM submissions WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await?;
    let just_submitted = matches!(after.as_str(), "submitted" | "pending_review")
        && kind.is_some()
        && (after != state || attempt_after != attempt);
    let event = if just_submitted {
        "submission_created"
    } else if after != "unsubmitted" {
        "submission_updated"
    } else {
        return Ok(());
    };
    super::live_events::submission_event(env, call, event, *id).await
}

async fn flag(env: &Env<'_>, account: i64, name: &str) -> Result<bool, JobError> {
    let login = env.login_pool();
    let site_admin_id = canvas_db::accounts::special(&login, "site_admin").await?.map(|a| a.id);
    let flags = canvas_flags::Env {
        pool: env.pool,
        registry: env.flags,
        site_admin_id,
        domain_root_account_id: None,
        local: env.local,
    };
    let target = canvas_flags::Target::existing(&flags, canvas_db::feature_flags::ContextRef::Account(account))
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    flags.feature_enabled(&target, name).await.map_err(|e| JobError::new(format!("{e:?}")))
}

/// `CutyCapt.snapshot_attachment_for_url`'s attachment: built on the
/// submission, stored, and saved (deduplicated by MD5 like `AttachmentFu`).
async fn store(env: &Env<'_>, submission_id: i64, root_account_id: i64, name: &str, bytes: &[u8]) -> Result<i64, JobError> {
    let pool = env.pool;
    let now = env.now();
    let error = |e: &dyn std::fmt::Debug| JobError::new(format!("Cannot store the snapshot: {e:?}"));
    let local = file_store::LocalStore::from_env(env.local).map_err(|e| error(&e))?;
    let root_account_id = crate::job_handlers::attachment_root(pool, root_account_id).await?;
    let namespace = format!("account_{root_account_id}");
    let md5 = file_store::md5_hex(bytes);
    let uuid = file_store::generate_uuid();
    let att = files::insert_attachment_at_position(
        pool,
        &files::NewAttachment {
            context_type: "Submission",
            context_id: submission_id,
            root_account_id,
            folder_id: None,
            user_id: None,
            filename: name,
            display_name: name,
            content_type: "image/png",
            uuid: &uuid,
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&namespace),
            size: Some(bytes.len() as i64),
            md5: Some(&md5),
            now,
        },
        None,
    )
    .await?;
    let instfs = file_store::instfs_enabled(pool, env.local).await.map_err(|e| error(&e))?.is_some();
    let root = if instfs {
        None
    } else {
        submit_homework::find_existing_md5_root(pool, &local, &att, &md5, &namespace, "image/png").await
    };
    if let Some(root) = root {
        sqlx::query(
            "UPDATE attachments SET root_attachment_id = $2,
                    filename = (SELECT filename FROM attachments WHERE id = $2) WHERE id = $1",
        )
        .bind(att.id)
        .bind(root)
        .execute(pool)
        .await?;
    } else {
        // an InstFS-hosted attachment gets no local thumbnail
        if local.store_attachment(pool, &att, bytes, now).await.map_err(|e| error(&e))?.is_none() {
            submit_homework::run_after_attachment_saved(env, &att, &local, bytes, now).await;
        }
    }
    Ok(att.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(setting: Value) -> Config {
        Config::from(&setting, None).expect("enabled")
    }

    #[test]
    fn disabled_without_path_or_service() {
        assert_eq!(Config::from(&json!({"domain_blacklist":["x"]}), None), None);
        assert!(Config::from(&Value::Null, Some(json!({"url":"http://s","key":"k"}))).is_some());
    }

    #[test]
    fn cuty_arguments_match_ruby() {
        let c = config(json!({"path":"/bin/cutycapt","delay":100,"lang":"fr"}));
        assert_eq!(c.cuty_arguments("/bin/cutycapt", "http://a/", "/tmp/x.png"), [
            "/bin/cutycapt", "--url=http://a/", "--out=/tmp/x.png", "--out-format=png",
            "--delay=100", "--max-wait=60000", "--header=Accept-Language:fr",
        ]);
    }

    #[tokio::test]
    async fn verify_url_blocks_schemes_domains_and_ips() {
        let c = config(json!({"path":"/bin/c","domain_blacklist":["Blocked.test"]}));
        assert!(!c.verify_url("file:///etc/passwd").await);
        assert!(!c.verify_url("http://sub.blocked.test/x").await);
        assert!(!c.verify_url("http://BLOCKED.test/x").await);
        assert!(!c.verify_url("http://127.0.0.1:8080/x").await);
        assert!(!c.verify_url("http://169.254.169.254/latest").await);
        assert!(!c.verify_url("http://10.1.2.3/").await);
        // the default blacklist has no IPv6 ranges
        assert!(c.verify_url("http://[::1]/").await);
        assert!(c.verify_url("http://198.18.206.10:8080/page").await);
        assert!(c.verify_url("https://user@8.8.8.8/x").await);
    }
}
