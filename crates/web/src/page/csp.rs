//! `ApplicationHelper#csp_enforced?` for a course page, and the `ENV.csp`
//! it adds (`include_custom_meta_tags`).

use canvas_db::PgPool;
use canvas_policy::facts::Settings;
use yaml_rust2::Yaml;

use super::Shell;
use super::shell::Owner;
use crate::api::Fallback;

/// `ENV.csp` (`csp_iframe_attribute`) and the `Content-Security-Policy`
/// prefix `add_csp_for_root` sets at render, before `set_response_headers`
/// appends `frame-ancestors`.
#[derive(Clone)]
pub struct Policy {
    pub env: String,
    pub header: String,
}

/// For the course whose account chain (root first, as [`chain_ids`]
/// returns it) is `chain`: `None` unless CSP is enforced there.
pub async fn course_policy(
    pool: &PgPool,
    shell: &Shell,
    course_id: i64,
    chain: &[i64],
) -> Result<Option<Policy>, Fallback> {
    course_policy_with_flag(pool, shell, course_id, chain, shell.flag(Owner::Root, "javascript_csp")).await
}

/// `ENV.csp` for a course under another root account than the domain's
/// (the shell already falls back when the domain root has the flag).
/// `root_flag` is `javascript_csp` on the course's own root account.
pub async fn other_root_course_env(
    pool: &PgPool,
    shell: &Shell,
    course_id: i64,
    account_id: i64,
    root_account_id: i64,
    root_flag: bool,
) -> Result<Option<Policy>, Fallback> {
    if root_account_id == shell.root.id || !root_flag {
        return Ok(None);
    }
    let chain = chain_ids(pool, account_id).await?;
    course_policy_with_flag(pool, shell, course_id, &chain, true).await
}

/// [`course_policy`] with `javascript_csp` read off the course's own root
/// account (`csp_context.root_account`), for a course outside the domain root.
pub async fn course_policy_with_flag(
    pool: &PgPool,
    shell: &Shell,
    course_id: i64,
    chain: &[i64],
    root_flag: bool,
) -> Result<Option<Policy>, Fallback> {
    build_policy(pool, shell, chain, Some(course_id), root_flag).await
}

/// For an account (or `brand_config_account` outside a course) whose chain
/// (root first) is `chain`: `None` unless CSP is enforced there.
pub async fn account_policy(
    pool: &PgPool,
    shell: &Shell,
    chain: &[i64],
    root_flag: bool,
) -> Result<Option<Policy>, Fallback> {
    build_policy(pool, shell, chain, None, root_flag).await
}

async fn build_policy(
    pool: &PgPool,
    shell: &Shell,
    chain: &[i64],
    course_id: Option<i64>,
    root_flag: bool,
) -> Result<Option<Policy>, Fallback> {
    if !root_flag {
        return Ok(None);
    }
    let AccountCsp { enabled, account: csp_account, locked } = account_csp(pool, chain).await?;
    if let Some(cid) = course_id {
        let course_settings = canvas_db::nav_tabs::settings_yaml(pool, "courses", cid).await?;
        let csp_disabled = Settings::parse(course_settings.as_deref()).truthy("csp_disabled");
        // `Course#csp_enabled?`: `account.csp_enabled? && (csp_locked? || !csp_disabled?)`
        if !(enabled && (locked || !csp_disabled)) {
            return Ok(None);
        }
    } else if !enabled {
        return Ok(None);
    }
    let csp_account = csp_account.ok_or(Fallback("csp account"))? % 10_000_000_000_000;

    // `csp_whitelisted_domains`: the CSP account's domains, the global list,
    // the files host; with tools, `Account.default`'s host and the tools'
    let mut base: Vec<String> = canvas_db::nav_tabs::csp_domains(pool, csp_account).await?;
    if let Some(list) = canvas_db::settings::get(pool, "csp.global_whitelist").await? {
        base.extend(list.split(',').map(|d| d.trim().to_string()).filter(|d| !d.is_empty()));
    }
    let default_host = if shell.default_host.is_empty() {
        shell.host.clone()
    } else {
        shell.default_host.clone()
    };
    let mut tools = vec![default_host.clone()];
    // the account's (`Lti::ContextToolFinder.all_tools_for(account)`,
    // whose 1.3 tools also pass `filter_by_unavailable_context_controls` under
    // the root's `lti_registrations_next`), then the course's own
    let accounts = canvas_db::nav_tabs::csp_tools(pool, "Account", chain).await?;
    let available = if accounts.iter().any(|t| t.1 != "1.1") && root_flag_registrations_next(shell, chain)? {
        let mut paths = vec![];
        let mut path = String::new();
        for a in chain {
            path.push_str(&format!("a{a}."));
            paths.push(path.clone());
        }
        Some(canvas_db::nav_tabs::available_deployment_ids(pool, &paths).await?)
    } else {
        None
    };
    let mut rows: Vec<_> = accounts
        .into_iter()
        .filter(|t| t.1 == "1.1" || available.as_ref().is_none_or(|d| d.contains(&t.0)))
        .collect();
    if let Some(cid) = course_id {
        rows.extend(canvas_db::nav_tabs::csp_tools(pool, "Course", &[cid]).await?);
    }
    for (_, _, domain, url) in rows {
        tools.extend(tool_domains(domain.as_deref(), url.as_deref()));
    }
    // `csp_files_domains`: canvadocs and inst-fs are off in test
    let files = vec![default_host];
    let list = |with_tools: bool| {
        let mut d: Vec<String> = base.iter().cloned().chain(files.iter().cloned()).collect();
        if with_tools {
            d.extend(tools.iter().cloned());
        }
        d.sort();
        d.dedup();
        d.join(" ")
    };
    let framed = list(true);
    let plain = list(false);
    Ok(Some(Policy {
        env: format!(
            "frame-src 'self' {framed} blob: rldb:; script-src 'self' 'unsafe-eval' 'unsafe-inline' {plain}; object-src 'self' {plain}; "
        ),
        header: format!("frame-src 'self' blob: rldb: {framed}; "),
    }))
}

/// `Account#csp_enabled?`, `#csp_account_id` and `#csp_locked?` for the
/// account whose chain (root first) is `chain`.
pub struct AccountCsp {
    pub enabled: bool,
    pub account: Option<i64>,
    pub locked: bool,
}

pub async fn account_csp(pool: &PgPool, chain: &[i64]) -> Result<AccountCsp, Fallback> {
    // `calculate_inherited_setting(:csp_inherited_data)`: root first, the
    // first locked value wins, else the last one set
    let mut enabled = false;
    let mut csp_account = None;
    let mut locked = false;
    for &a in chain {
        let raw = canvas_db::nav_tabs::settings_yaml(pool, "accounts", a).await?;
        let Some(Yaml::Hash(h)) = Settings::parse(raw.as_deref()).get("csp_inherited_data").cloned() else {
            continue;
        };
        // symbol keys serialize as `:value`
        let get = |k: &str| {
            h.iter()
                .find(|(key, _)| key.as_str().is_some_and(|s| s.trim_start_matches(':') == k))
                .map(|(_, v)| v.clone())
        };
        // `csp_data&.dig(:value) || [false, nil]`
        let v = match get("value") {
            Some(Yaml::Array(v)) => v,
            None | Some(Yaml::Null) => vec![],
            Some(_) => return Err(Fallback("csp_inherited_data shape")),
        };
        enabled = matches!(v.first(), Some(Yaml::Boolean(true)));
        csp_account = v.get(1).and_then(|g| match g {
            Yaml::Integer(i) => Some(*i),
            _ => None,
        });
        locked = matches!(get("locked"), Some(Yaml::Boolean(true)));
        if locked {
            break;
        }
    }
    Ok(AccountCsp { enabled, account: csp_account, locked })
}

/// The account and its ancestors, root first.
pub async fn chain_ids(pool: &PgPool, account_id: i64) -> Result<Vec<i64>, Fallback> {
    Ok(canvas_db::page_env_store::account_chain_settings(pool, account_id).await?.iter().map(|a| a.id).collect())
}

/// `Csp::Domain.domains_for_tool`.
fn tool_domains(domain: Option<&str>, url: Option<&str>) -> Vec<String> {
    let host = |u: &str| u.parse::<axum::http::Uri>().ok().and_then(|u| u.host().map(str::to_string));
    let base = domain
        .filter(|d| !d.is_empty())
        .map(|d| host(d).unwrap_or_else(|| d.to_string()))
        .or_else(|| url.and_then(host));
    match base {
        Some(b) => {
            let b = b.to_lowercase();
            vec![b.clone(), format!("*.{b}")]
        }
        None => vec![],
    }
}

/// `lti_registrations_next` on the course's root (`chain[0]`); only the
/// domain root's is loaded, so another root's falls back.
fn root_flag_registrations_next(shell: &Shell, chain: &[i64]) -> Result<bool, Fallback> {
    if chain.first() != Some(&shell.root.id) {
        return Err(Fallback("CSP with LTI 1.3 tools under another root"));
    }
    Ok(shell.flag(Owner::Root, "lti_registrations_next"))
}
