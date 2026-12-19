//! `Canvas::Cdn.config`, and its `host`, which Rails puts on every
//! fingerprinted asset URL (`config.action_controller.asset_host`).
use canvas_core::yaml;
use std::{env, fs, path::PathBuf, sync::OnceLock};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// `Canvas::Cdn.config`: `Canvas.load_config_file_or_consul("canvas_cdn",
/// failsafe_cache: true)` (this environment's yml section, else Consul's private
/// `canvas_cdn.yml`, cached to `config/canvas_cdn.yml.cached`) with
/// `credentials.canvas_cdn_creds` merged over it. A JSON object, empty when unset.
pub async fn config(environment: &str) -> Result<serde_json::Value> {
    let test = environment == "test";
    let path = PathBuf::from(env::var_os("CANVAS_CDN_CONFIG").unwrap_or_else(|| {
        PathBuf::from(env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into())).join("config/canvas_cdn.yml").into()
    }));
    let file = match fs::read_to_string(&path) {
        Ok(text) => yaml::decode(&text).map_err(|_| "Cannot parse canvas_cdn.yml")?.as_json()?[environment].take(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && env::var_os("CANVAS_CDN_CONFIG").is_none() => {
            serde_json::Value::Null
        }
        Err(e) => return Err(e.into()),
    };
    let mut config = match file {
        serde_json::Value::Object(map) => map,
        // `load_config_from_consul` rescues a Consul error (or bad YAML) to `{}`.
        _ => crate::dynamic_settings::find(None)
            .tree("private")
            .failsafe_cache()
            .get_failsafe(None, test, "canvas_cdn.yml")
            .await
            .and_then(|raw| yaml::decode(&raw).ok()?.as_json().ok())
            .and_then(|v| match v {
                serde_json::Value::Object(map) => Some(map),
                _ => None,
            })
            .unwrap_or_default(),
    };
    if let Some(serde_json::Value::Object(creds)) = crate::vault::credential("canvas_cdn_creds", test)
        .ok()
        .flatten()
        .map(|c| crate::routes::misc::yaml_to_json_simple(&c))
    {
        config.extend(creds);
    }
    Ok(serde_json::Value::Object(config))
}

/// `Canvas::Cdn.config.host`, empty when unset.
pub async fn host_for(environment: &str) -> Result<String> {
    Ok(config(environment).await?["host"].as_str().unwrap_or_default().to_owned())
}

static HOST: OnceLock<Option<String>> = OnceLock::new();

/// Loads the process's `Canvas::Cdn.config.host` once, at boot (Rails
/// memoizes `Canvas::Cdn.config` per process). A config that fails to load
/// leaves the host unset. An empty string is a host: Ruby treats `""` as true.
pub async fn init(environment: &str) {
    let host = match config(environment).await {
        Ok(c) => c["host"].as_str().map(str::to_owned),
        Err(e) => {
            tracing::error!("canvas_cdn.yml: {e}");
            None
        }
    };
    let _ = HOST.set(host);
}

/// `Canvas::Cdn.config.host` as [`init`] loaded it.
pub fn host() -> Option<&'static str> {
    HOST.get().and_then(Option::as_deref)
}

/// `ActionView::Helpers::AssetUrlHelper#compute_asset_host` for the asset
/// host lambda's answer: a host with a scheme (or `//`) as it is, else the
/// request's protocol before it.
pub fn asset_host(scheme: &str) -> Option<String> {
    let host = host()?;
    Some(if uri_like(host) { host.to_string() } else { format!("{scheme}://{host}") })
}

/// `ActionView::Helpers::AssetUrlHelper::URI_REGEXP`.
pub fn uri_like(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.starts_with("//")
        || lower.starts_with("cid:")
        || lower.starts_with("data:")
        || lower
            .split_once("://")
            .is_some_and(|(s, _)| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'))
}

/// `javascript_path`/`stylesheet_path` (`dir` "javascripts"/"stylesheets")
/// of an `active_brand_config_url`: under a bare CDN host it is a relative
/// source, which Rails puts under the public asset directory.
pub fn tag_source(dir: &str, url: String) -> String {
    if url.starts_with('/') || uri_like(&url) { url } else { format!("/{dir}/{url}") }
}

/// `asset_path` of a path a helper already computed (`preload_link_tag(font_path(..))`):
/// a relative one, as `"https:/dist/.."` under an empty CDN host, gets a leading slash.
pub fn repath(url: String) -> String {
    if url.starts_with('/') || uri_like(&url) { url } else { format!("/{url}") }
}

/// `request.scheme` from a base URL (`"https://host"`).
pub fn scheme_of(base_url: &str) -> &str {
    base_url.split_once("://").map_or("http", |(s, _)| s)
}

/// `File.join(host, path)`: one slash between them.
pub fn join(host: &str, path: &str) -> String {
    format!("{}/{}", host.trim_end_matches('/'), path.trim_start_matches('/'))
}
