//! The part of `routes::lti::authorize` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/authorize.rs.

use crate::api::Fallback;

/// `Lti::KeyStorage.present_key` via `DynamicSettings.find("lti-keys", tree: :store)["jwk-present.json"]`.
pub async fn present_key_raw(pool: &canvas_db::PgPool, test_mode: bool) -> Option<String> {
    crate::dynamic_settings::find(Some("lti-keys"))
        .tree("store")
        .get_failsafe(Some(pool), test_mode, "jwk-present.json")
        .await
        .filter(|v| !v.is_empty())
}

/// `DeveloperKey#test_cluster_only` check: `ApplicationController.test_cluster?` is `false`.
pub async fn dev_key_test_cluster_blocked(
    pool: &canvas_db::PgPool,
    test_cluster_only: bool,
) -> Result<bool, Fallback> {
    if !test_cluster_only {
        return Ok(false);
    }
    Ok(canvas_db::settings::get(pool, "dev_key_test_cluster_checks_enabled")
        .await?
        .is_some_and(|v| !v.trim().is_empty()))
}

pub fn origin_from_url(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme_l = scheme.to_ascii_lowercase();
    if !matches!(scheme_l.as_str(), "http" | "https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) => (h, p.parse::<u16>().ok()),
        _ => (host_port, None),
    };
    if host.is_empty() {
        return None;
    }
    let default_port = if scheme_l == "http" { 80 } else { 443 };
    Some(match port.filter(|p| *p != default_port) {
        Some(p) => format!("{scheme_l}://{host}:{p}"),
        None => format!("{scheme_l}://{host}"),
    })
}
