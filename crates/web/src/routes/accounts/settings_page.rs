//! `AccountsController#settings` (`GET /accounts/{account_id}/settings`).
//!
//! Renders the Account Settings tabbed page via `crate::page::AccountShell`,
//! matching `app/controllers/accounts_controller.rb#settings` and
//! `app/views/accounts/settings.html.erb`.

use crate::redirect::html_escape;
use std::collections::HashMap;
use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::accounts_ext_rows as edb;
use canvas_db::accounts_roles_rows as rdb;
use canvas_db::accounts_rows::{self as adb, AccountRow};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use super::settings_data::{CROWDSOURCED_LOCALES, LOCALES, zone_options};
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

/// Rails `1.decimal_megabytes`.
const MB: i64 = 1_000_000;

pub async fn settings(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| settings_page(req, account_id, headers)).await
}


fn html_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn parse_yaml_hash(raw: Option<&str>) -> Vec<(Yaml, Yaml)> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    match yaml::decode(s) {
        Ok(Yaml::Hash(e)) | Ok(Yaml::HashWithIndifferentAccess(e)) => e,
        _ => Vec::new(),
    }
}

fn yget<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(v),
        _ => None,
    })
}

fn ybool(v: Option<&Yaml>, default: bool) -> bool {
    match v {
        None | Some(Yaml::Nil) => default,
        Some(Yaml::Bool(b)) => *b,
        Some(Yaml::Str(s)) => !matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "f" | "false" | "off" | "no" | "n"
        ),
        Some(Yaml::Int(n)) => *n != 0,
        _ => true,
    }
}

fn ystr<'a>(v: Option<&'a Yaml>) -> Option<&'a str> {
    match v {
        Some(Yaml::Str(s)) | Some(Yaml::Symbol(s)) if !s.is_empty() => Some(s.as_str()),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
struct InheritedBool {
    value: bool,
    locked: bool,
    inherited: bool,
}

/// Resolves an inheritable boolean setting along `chain` (ordered child -> ... -> root).
fn resolve_inheritable_bool(
    chain_settings: &[Vec<(Yaml, Yaml)>],
    key: &str,
    default: bool,
) -> InheritedBool {
    // Walk from root (last) down to child (index 0)
    let mut current_val = default;
    let mut inherited = false;
    let len = chain_settings.len();
    for (rev_idx, entries) in chain_settings.iter().rev().enumerate() {
        let is_self = rev_idx + 1 == len;
        if let Some(Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h)) = yget(entries, key) {
            let v = yget(h, "value").map(|val| ybool(Some(val), default));
            let l = ybool(yget(h, "locked"), false);
            if let Some(bv) = v {
                current_val = bv;
                if is_self {
                    return InheritedBool {
                        value: bv,
                        locked: l,
                        inherited: false,
                    };
                }
                if l {
                    return InheritedBool {
                        value: bv,
                        locked: true,
                        inherited: true,
                    };
                }
                inherited = true;
            }
        } else if let Some(raw) = yget(entries, key).filter(|v| !matches!(v, Yaml::Nil)) {
            // Rails `calculate_inherited_setting`: a non-hash value is `{ locked: false, value: raw }`
            let bv = ybool(Some(raw), default);
            if is_self {
                return InheritedBool { value: bv, locked: false, inherited: false };
            }
            current_val = bv;
            inherited = true;
        }
    }
    InheritedBool {
        value: current_val,
        locked: false,
        inherited,
    }
}

fn resolve_inheritable_str(
    chain_settings: &[Vec<(Yaml, Yaml)>],
    key: &str,
) -> (Option<String>, bool, bool) {
    let mut current_val: Option<String> = None;
    let mut inherited = false;
    let len = chain_settings.len();
    for (rev_idx, entries) in chain_settings.iter().rev().enumerate() {
        let is_self = rev_idx + 1 == len;
        if let Some(Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h)) = yget(entries, key) {
            let v = match yget(h, "value") {
                Some(Yaml::Str(s)) if !s.is_empty() => Some(s.clone()),
                Some(Yaml::Int(n)) => Some(n.to_string()),
                _ => None,
            };
            let l = ybool(yget(h, "locked"), false);
            if v.is_some() {
                current_val = v;
                if is_self {
                    return (current_val, l, false);
                }
                if l {
                    return (current_val, true, true);
                }
                inherited = true;
            }
        }
    }
    (current_val, false, inherited)
}

pub(super) fn service_enabled(allowed_services: Option<&str>, svc: &str) -> bool {
    let default_on = matches!(svc, "google_drive" | "google_docs_previews" | "diigo");
    let Some(raw) = allowed_services.filter(|s| !s.trim().is_empty()) else {
        return default_on;
    };
    let parts: Vec<&str> = raw.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return default_on;
    }
    if parts.iter().any(|&p| p == "none") {
        return false;
    }
    let hardcoded = !parts[0].starts_with('+') && !parts[0].starts_with('-');
    if hardcoded {
        parts.contains(&svc)
    } else {
        let plus = format!("+{svc}");
        let minus = format!("-{svc}");
        let mut on = default_on;
        for p in parts {
            if p == plus {
                on = true;
            } else if p == minus {
                on = false;
            }
        }
        on
    }
}

fn effective_quota_mb(chain: &[AccountRow], kind: &str) -> i64 {
    let default_mb = match kind {
        "course" => 500,
        "user" => 50,
        "group" => 50,
        _ => 500,
    };
    for a in chain {
        let val = match kind {
            "course" => a.default_storage_quota,
            "user" => a.default_user_storage_quota,
            "group" => a.default_group_storage_quota,
            _ => None,
        };
        if let Some(bytes) = val {
            return bytes / MB;
        }
    }
    default_mb
}

fn format_tiny_time(hms: &str) -> String {
    let parts: Vec<&str> = hms.split(':').collect();
    if parts.len() != 3 {
        return hms.to_string();
    }
    let Ok(h) = parts[0].parse::<u32>() else {
        return hms.to_string();
    };
    let Ok(m) = parts[1].parse::<u32>() else {
        return hms.to_string();
    };
    let ampm = if h < 12 { "am" } else { "pm" };
    let h12 = match h % 12 {
        0 => 12,
        n => n,
    };
    // en `time.formats.tiny` is "%l:%M%P"
    format!("{h12:>2}:{m:02}{ampm}")
}

fn render_checkbox(
    out: &mut String,
    name: &str,
    id: &str,
    checked: bool,
    disabled: bool,
    extra_attrs: &str,
) {
    if !disabled {
        let _ = write!(
            out,
            r#"<input name="{name}" type="hidden" value="0" autocomplete="off" />"#,
            name = html_esc(name)
        );
    }
    let _ = write!(
        out,
        r#"<input{} type="checkbox" value="1"{}{} name="{}" id="{}" />"#,
        extra_attrs,
        if checked { r#" checked="checked""# } else { "" },
        if disabled { r#" disabled="disabled""# } else { "" },
        html_esc(name),
        html_esc(id),
    );
}

fn render_inheritable_rows(
    out: &mut String,
    key: &str,
    label: &str,
    lock_label: &str,
    st: InheritedBool,
    row_class: Option<&str>,
    include_lock: bool,
    rqd_mode: bool,
) {
    let disabled = st.locked && st.inherited;
    let cls = row_class
        .map(|c| format!(r#" class="{c}""#))
        .unwrap_or_default();
    let val_name = format!("account[settings][{key}][value]");
    let val_id = format!("account_settings_{key}_value");
    let _ = write!(out, "<tr{cls}>\n  <td colspan=\"2\">");
    if !include_lock {
        out.push('\n');
    }
    render_checkbox(out, &val_name, &val_id, st.value, disabled, "");
    let _ = write!(
        out,
        "\n    <label for=\"{}\">{}</label>",
        html_esc(&val_id),
        html_esc(label)
    );
    if rqd_mode {
        out.push_str(
            r#"
      <button class='Button Button--icon-action rqd_help_btn' type='button'>
        <i class='icon-info'></i>
        <span class='screenreader-only'>About restrict quantitative data</span>
      </button>"#,
        );
    }
    out.push_str("\n  </td>\n</tr>\n");
    if include_lock && !disabled {
        let lock_name = format!("account[settings][{key}][locked]");
        let lock_id = format!("account_settings_{key}_locked");
        let lock_checked = if rqd_mode {
            st.locked && st.value
        } else {
            st.locked
        };
        let lock_disabled = rqd_mode && !st.value;
        let _ = writeln!(out, "<tr{cls}>\n  <td colspan=\"2\" class=\"sub_checkbox\">");
        render_checkbox(out, &lock_name, &lock_id, lock_checked, lock_disabled, "");
        let _ = write!(
            out,
            "\n    <label for=\"{}\">{}</label>\n  </td>\n</tr>\n",
            html_esc(&lock_id),
            html_esc(lock_label)
        );
    }
}

fn role_display_sort_key(r: &rdb::RoleRow) -> (i32, String) {
    let built_in_idx = if r.is_built_in() {
        match r.name.as_str() {
            "AccountAdmin" => 0,
            "StudentEnrollment" => 0,
            "TeacherEnrollment" => 1,
            "TaEnrollment" => 2,
            "DesignerEnrollment" => 3,
            "ObserverEnrollment" => 4,
            _ => 50,
        }
    } else {
        100
    };
    (built_in_idx, r.name.to_ascii_lowercase())
}

fn role_label(r: &rdb::RoleRow) -> String {
    if r.is_built_in() {
        match r.name.as_str() {
            "AccountAdmin" => "Account Admin".into(),
            "StudentEnrollment" => "Student".into(),
            "TeacherEnrollment" => "Teacher".into(),
            "TaEnrollment" => "TA".into(),
            "DesignerEnrollment" => "Designer".into(),
            "ObserverEnrollment" => "Observer".into(),
            other => other.to_string(),
        }
    } else {
        r.name.clone()
    }
}

/// `will_paginate(@announcements, params: {anchor: "tab-announcements"})`
/// with `WillPaginateHelper::AccessibleLinkRenderer` (inner window 4,
/// outer window 1); empty for a single page.
fn announcements_will_paginate(account_raw: &str, current: i64, total: i64, query: &str) -> String {
    if total <= 1 {
        return String::new();
    }
    let (inner, outer) = (4i64, 1i64);
    let (mut from, mut to) = (current - inner, current + inner);
    if to > total {
        from -= to - total;
        to = total;
    }
    if from < 1 {
        to += 1 - from;
        from = 1;
        to = to.min(total);
    }
    let mut pages: Vec<Option<i64>> = Vec::new();
    if outer + 3 < from {
        pages.extend((1..=outer + 1).map(Some));
        pages.push(None);
    } else {
        pages.extend((1..from).map(Some));
    }
    pages.extend((from..=to).map(Some));
    if total - outer - 2 > to {
        pages.push(None);
        pages.extend((total - outer..=total).map(Some));
    } else {
        pages.extend((to + 1..=total).map(Some));
    }
    // `url_for` keeps the route defaults `context_id` and `context_type`
    let raw = html_escape(account_raw);
    let href = |p: i64| {
        let mut pairs = vec![format!("context_id={raw}"), "context_type=Account".into(), format!("page={p}")];
        pairs.extend(query.split('&').filter(|s| !s.is_empty()).map(str::to_owned));
        pairs.sort_by(|a, b| a.split('=').next().cmp(&b.split('=').next()));
        format!("/accounts/{raw}/settings?{}#tab-announcements", pairs.join("&amp;"))
    };
    let rel = |p: i64| match (p == current - 1, p == current + 1, p == 1) {
        (true, _, true) => " rel=\"prev start\"",
        (true, _, false) => " rel=\"prev\"",
        (_, true, true) => " rel=\"next start\"",
        (_, true, false) => " rel=\"next\"",
        (_, _, true) => " rel=\"start\"",
        _ => "",
    };
    let mut parts = Vec::new();
    if current > 1 {
        parts.push(format!(
            "<a class=\"previous_page\" aria-label=\"Previous Page\"{} href=\"{}\">&#8592; Previous</a>",
            rel(current - 1),
            href(current - 1)
        ));
    } else {
        parts.push("<span class=\"previous_page disabled\" aria-label=\"Previous Page\">&#8592; Previous</span>".into());
    }
    for p in pages {
        parts.push(match p {
            None => "<span class=\"gap\">&hellip;</span>".into(),
            Some(p) if p == current => format!("<em class=\"current\" aria-label=\"Page {p}\">{p}</em>"),
            Some(p) => format!("<a{} aria-label=\"Page {p}\" href=\"{}\">{p}</a>", rel(p), href(p)),
        });
    }
    if current < total {
        parts.push(format!(
            "<a class=\"next_page\" aria-label=\"Next Page\" rel=\"next\" href=\"{}\">Next &#8594;</a>",
            href(current + 1)
        ));
    } else {
        parts.push("<span class=\"next_page disabled\" aria-label=\"Next Page\">Next &#8594;</span>".into());
    }
    format!("<div role=\"navigation\" aria-label=\"Pagination\" class=\"pagination\">{}</div>", parts.join(" "))
}

async fn settings_page(req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let query = req.params.to_query(&["page", "context_id", "context_type"]);
    let shell = Shell::load_k5_any_services(&req).await?;
    let account_id = match super::page_account_id(&req, &shell, &account_raw, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };

    const EXTRA_RIGHTS: &[&str] = &[
        "read_as_admin",
        "manage_account_settings",
        "manage_storage_quotas",
        "manage_site_settings",
        "read_reports",
        "manage_interaction_alerts",
        "view_feature_flags",
        "manage_feature_flags",
        "manage_lti_add",
        "manage_lti_edit",
        "manage_lti_delete",
        "manage_nav_menu_links",
        "manage_alerts",
        "read_sis",
        "manage_sis",
        "delete_course_template",
        "edit_course_template",
        "add_course_template",
        "manage_account_memberships",
        "manage_files_add",
        "manage_files_edit",
        "manage_internal_settings",
    ];
    let ctx = AccountShell::load_or_site_admin(&req, &shell, account_id, EXTRA_RIGHTS).await?;
    crate::after_write::note_error_at(crate::page::error_pages::ErrorAt::new("Account", account_id, Some("settings")));
    let pool = req.ctx.app.db.default_pool();
    let mut env = Map::new();
    crate::page::rce::insert_rce_js_env(
        &mut env,
        &crate::page::rce::RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: true,
            context: crate::page::rce::RceContext::Account {
                account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
            },
            account_chain: None,
        },
    )
    .await?;

    if !ctx.can("read_as_admin") {
        return crate::routes::groups_collab::pages::render_unauthorized_in_account_env(
            &req, &shell, &headers, ctx, env, None,
        ).await;
    }

    let chain = adb::account_chain(pool, account_id).await?;
    let Some(account) = chain.first() else {
        return Err(Fallback::NOT_FOUND);
    };
    let _root_account = chain.last().unwrap_or(account);
    let root_id = account.resolved_root_account_id();
    let is_root = account.is_root();
    let primary_settings_root = is_root;
    let site_admin = account_id == shell.site_admin;
    // `Account#to_param`
    let account_param = if site_admin { "site_admin".to_string() } else { account_id.to_string() };

    let chain_settings: Vec<Vec<(Yaml, Yaml)>> = chain
        .iter()
        .map(|a| parse_yaml_hash(a.settings.as_deref()))
        .collect();
    let acct_settings = &chain_settings[0];
    let root_settings = chain_settings.last().unwrap_or(acct_settings);

    // Guard complex sub-sections only when non-empty / active
    let extras = edb::account_settings_extras(pool, account_id, root_id).await?;
    // `_external_integration_keys` shows the keys the user may read or write.
    // Rights come from `ExternalIntegrationKey.key_type` registrations, and
    // nothing in this app registers one (only specs, in their own process),
    // so stored keys grant nothing and the fieldset never renders.


    // Evaluate feature flags
    let env_flags = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let acct_target = Target::account(&env_flags, account_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let root_target = Target::account(&env_flags, root_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let sa_target = Target::account(&env_flags, shell.site_admin)
        .await
        .map_err(crate::api::raised::db_err)?;

    let fe = |t: Target, name: &'static str| {
        let env_ref = &env_flags;
        async move {
            env_ref.feature_enabled(&t, name).await.map_err(crate::routes::courses::flag_error)
        }
    };
    let fa = |t: Target, name: &'static str| {
        let env_ref = &env_flags;
        async move {
            env_ref.feature_allowed(&t, name).await.map_err(crate::routes::courses::flag_error)
        }
    };

    let ms_sync_ff = is_root && fe(acct_target.clone(), "microsoft_group_enrollments_syncing").await?;
    let csp_ff = fe(root_target.clone(), "javascript_csp").await?;
    let sis_grade_export = crate::page::sis_grade_export_enabled(&req, &shell, None, account_id).await?;
    let horizon_ff = fe(acct_target.clone(), "horizon_course_setting").await?;
    let membership_ff = fe(root_target.clone(), "membership_service_for_lti_tools").await?;
    let nav_menu_ff = fe(root_target.clone(), "nav_menu_links").await?;
    let rqd_ff = fe(root_target.clone(), "restrict_quantitative_data").await?;
    let course_pace_ff = fe(root_target.clone(), "course_pace_enable_from_account_setting").await?;
    let obs_appt_ff = fe(sa_target.clone(), "observer_appointment_groups").await?;
    let gb_names_ff = fe(sa_target.clone(), "gradebook_show_first_last_names").await?;
    let slack_ff = !site_admin && primary_settings_root && fe(acct_target.clone(), "slack_notifications").await?;
    let gdocs_ff = !site_admin && primary_settings_root
        && fe(acct_target.clone(), "google_docs_domain_restriction").await?;
    let limited_access_ff = fe(root_target.clone(), "allow_limited_access_for_students").await?;
    let new_sis_ff = fe(acct_target.clone(), "new_sis_integrations").await?;
    let post_grades_allowed = fa(acct_target.clone(), "post_grades").await?;
    let inbox_settings_ff = !site_admin && is_root && fe(sa_target.clone(), "inbox_settings").await?;
    let emoji_allowed = !site_admin && primary_settings_root && fa(acct_target.clone(), "submission_comment_emojis").await?;
    let create_subaccount_picker_ff =
        primary_settings_root && fe(acct_target.clone(), "create_course_subaccount_picker").await?;
    let smart_alerts_ff = fe(root_target.clone(), "smart_alerts").await?;
    let ada_chatbot_ff = fe(root_target.clone(), "ada_chatbot").await?;

    // Check extra permissions on root_account & site_admin
    let me = shell.user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account_id), AccountId(root_id), AccountId(shell.site_admin)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let mut pf = PolicyFlags::new(&req.ctx.app.flags);
    let now = req.ctx.clock.now_naive();
    let (root_read_sis, root_manage_sis, sa_manage) = pf
        .settle(&env_flags, |flags| {
            let p = Policy::new(&facts, flags, now);
            let r = p.account(AccountId(root_id));
            let sa = p.account(AccountId(shell.site_admin));
            (
                p.grants(r, Some(UserId(me)), "read_sis"),
                p.grants(r, Some(UserId(me)), "manage_sis"),
                p.grants(sa, Some(UserId(me)), "manage"),
            )
        })
        .await
        .map_err(crate::routes::courses::flag_error)?;
    // `sa_manage` controls the Impact settings fieldset rendered below.

    let page_no = match req.params.value("page") {
        None => Some(1),
        Some(crate::api::Param::Str(raw)) if raw.is_empty() => Some(1),
        Some(crate::api::Param::Str(raw)) => raw.parse::<i64>().ok(),
        _ => None,
    };
    let all_announcements = edb::account_settings_announcements_full(pool, account_id, i64::MAX).await?;
    let total_pages = (all_announcements.len() as i64 + 9) / 10;
    let Some(page_no) = page_no.filter(|n| (1..=total_pages.max(1)).contains(n)) else {
        let page = ctx.page(Page { env, ..Default::default() });
        return page::error_pages::not_found_in_context(&req, &shell, &headers, page).await;
    };
    let pagination = announcements_will_paginate(&account_raw, page_no, total_pages, &query);
    let announcements: Vec<_> =
        all_announcements.into_iter().skip(((page_no - 1) * 10) as usize).take(10).collect();
    let ann_ids: Vec<i64> = announcements.iter().map(|a| a.id).collect();
    let ann_role_rows = edb::load_notification_roles(pool, &ann_ids).await?;
    let mut ann_roles_by_id: HashMap<i64, Vec<edb::NotificationRoleRow>> = HashMap::new();
    for r in ann_role_rows {
        ann_roles_by_id
            .entry(r.account_notification_id)
            .or_default()
            .push(r);
    }

    // Roles: built-in + custom for this account chain
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let built_in_roles = rdb::built_in_roles(pool, root_id).await?;
    let custom_roles = rdb::custom_roles_in_accounts(pool, &chain_ids, &["active"]).await?;

    let mut account_roles: Vec<rdb::RoleRow> = built_in_roles
        .iter()
        .filter(|r| r.name == "AccountAdmin")
        .cloned()
        .collect();
    for cr in &custom_roles {
        if cr.is_account_role() && cr.workflow_state == "active" {
            account_roles.push(cr.clone());
        }
    }
    account_roles.sort_by_key(role_display_sort_key);

    let mut course_roles: Vec<rdb::RoleRow> = built_in_roles
        .iter()
        .filter(|r| {
            matches!(
                r.name.as_str(),
                "StudentEnrollment"
                    | "TeacherEnrollment"
                    | "TaEnrollment"
                    | "DesignerEnrollment"
                    | "ObserverEnrollment"
            )
        })
        .cloned()
        .collect();
    for cr in &custom_roles {
        if !cr.is_account_role() && cr.workflow_state == "active" {
            course_roles.push(cr.clone());
        }
    }
    course_roles.sort_by_key(role_display_sort_key);

    // Account users (Admins tab)
    let mut admin_rows = edb::account_settings_admins(pool, account_id).await?;
    // `available_account_roles`, unsorted: the custom account roles by id,
    // then AccountAdmin
    let role_order: HashMap<i64, usize> = custom_roles
        .iter()
        .filter(|r| r.is_account_role())
        .chain(built_in_roles.iter().filter(|r| r.name == "AccountAdmin"))
        .enumerate()
        .map(|(i, r)| (r.id, i))
        .collect();
    // [role position, Canvas::ICU.collation_key(sortable_name)]
    let keys: Vec<String> = admin_rows.iter().map(|a| a.sortable_name.clone().unwrap_or_default()).collect();
    let mut icu_rank = vec![0usize; keys.len()];
    for (rank, i) in canvas_db::courses_rows::icu_sort_order(pool, &keys).await?.into_iter().enumerate() {
        icu_rank[i] = rank;
    }
    let mut order: Vec<usize> = (0..admin_rows.len()).collect();
    order.sort_by_key(|&i| (role_order.get(&admin_rows[i].role_id).copied().unwrap_or(usize::MAX), icu_rank[i]));
    let mut slots: Vec<Option<edb::AccountSettingsAdminRow>> = admin_rows.drain(..).map(Some).collect();
    let admin_rows: Vec<edb::AccountSettingsAdminRow> = order.into_iter().filter_map(|i| slots[i].take()).collect();
    // Non-root or custom-role account_user subset checks can be complex; for standard
    // AccountAdmin / same-role admins where user has `manage_account_memberships`, allow.
    let can_manage_memberships = ctx.can("manage_account_memberships");
    let available_roles_for_add: Vec<&rdb::RoleRow> = if can_manage_memberships {
        account_roles.iter().collect()
    } else {
        Vec::new()
    };

    // Auth provider check for `open_registration`
    let has_canvas_auth = edb::has_active_auth_provider(pool, root_id, "canvas").await?;
    let has_delegated_auth = edb::has_non_canvas_auth_provider(pool, root_id).await?;

    // Terms of Service (when root && manage_site_settings)
    let tos_row = if !site_admin && is_root && ctx.can("manage_site_settings") {
        match canvas_db::auth_rows::find_terms_of_service(pool, account_id).await? {
            Some(t) => Some(t),
            None => {
                // write-safety: ON CONFLICT DO NOTHING; Rails' rerun finds it
                adb::create_default_terms_of_service(pool, account_id, false, now).await?;
                canvas_db::auth_rows::find_terms_of_service(pool, account_id).await?
            }
        }
    } else {
        None
    };

    // App Center plugin enabled?
    let app_center_enabled = edb::find_plugin_setting(pool, "app_center")
        .await?
        .is_some_and(|p| !p.disabled.unwrap_or(false));

    // CSP settings
    let (csp_enabled, csp_inherited, csp_locked) = {
        // csp_inherited? compares the stored owner (including nil)
        // to the current account's global id.
        let root_first: Vec<_> = chain_ids.iter().rev().copied().collect();
        let csp = crate::page::csp::account_csp(pool, &root_first).await?;
        (csp.enabled, csp.account != Some(shell.global_id(account_id)), csp.locked)
    };

    let base_url = req.base_url();
    let can_manage_settings = ctx.can("manage_account_settings");
    let can_manage_quotas = ctx.can("manage_storage_quotas");
    let can_manage_site = ctx.can("manage_site_settings");
    let can_read_reports = ctx.can("read_reports");
    let can_manage_alerts = ctx.can("manage_alerts");
    let can_manage_interaction_alerts = ctx.can("manage_interaction_alerts");
    let can_view_ff = ctx.can("view_feature_flags");

    // ---- Build JS ENV ----
    let js_permissions = json!({
        "manage_feature_flags": ctx.can("manage_feature_flags"),
        "add_tool_manually": ctx.can("manage_lti_add"),
        "edit_tool_manually": ctx.can("manage_lti_edit"),
        "delete_tool_manually": ctx.can("manage_lti_delete"),
        "manage_nav_menu_links": ctx.can("manage_nav_menu_links"),
    });
    let can_set_token =
        ctx.can("manage_lti_add") || ctx.can("manage_lti_edit") || ctx.can("manage_lti_delete");

    let course_creation_settings = if is_root && !site_admin {
        json!({
            "teachers_can_create_courses": ybool(yget(acct_settings, "teachers_can_create_courses"), false),
            "students_can_create_courses": ybool(yget(acct_settings, "students_can_create_courses"), false),
            "no_enrollments_can_create_courses": ybool(yget(acct_settings, "no_enrollments_can_create_courses"), false),
            "teachers_can_create_courses_anywhere": ybool(yget(acct_settings, "teachers_can_create_courses_anywhere"), true),
            "students_can_create_courses_anywhere": ybool(yget(acct_settings, "students_can_create_courses_anywhere"), true),
        })
    } else {
        json!({})
    };

    let masked_app_center = ystr(yget(acct_settings, "app_center_access_token")).map(|s| {
        let truncated: String = s.chars().take(5).collect();
        Value::String(truncated)
    });

    let account_roles_json: Vec<Value> = account_roles
        .iter()
        .map(|r| json!({ "id": r.id.to_string(), "label": role_label(r) }))
        .collect();

    env.insert(
        "APP_CENTER".into(),
        json!({ "enabled": app_center_enabled, "can_set_token": can_set_token }),
    );
    env.insert(
        "LTI_LAUNCH_URL".into(),
        json!(format!("/accounts/{account_param}/lti/tool_proxy_registration")),
    );
    env.insert(
        "EXTERNAL_TOOLS_CREATE_URL".into(),
        json!(format!("{base_url}/accounts/{account_id}/external_tools")),
    );
    env.insert(
        "TOOL_CONFIGURATION_SHOW_URL".into(),
        json!(format!(
            "{base_url}/api/lti/accounts/{account_id}/developer_keys/:developer_key_id/tool_configuration"
        )),
    );
    env.insert(
        "MEMBERSHIP_SERVICE_FEATURE_FLAG_ENABLED".into(),
        json!(membership_ff),
    );
    env.insert("CONTEXT_BASE_URL".into(), json!(format!("/accounts/{account_id}")));
    env.insert(
        "MASKED_APP_CENTER_ACCESS_TOKEN".into(),
        masked_app_center.unwrap_or(Value::Null),
    );
    env.insert("PERMISSIONS".into(), js_permissions);
    env.insert(
        "CSP".into(),
        json!({ "enabled": csp_enabled, "inherited": csp_inherited, "settings_locked": csp_locked }),
    );
    env.insert(
        "MICROSOFT_SYNC".into(),
        json!({
            "CLIENT_ID": Value::Null,
            "REDIRECT_URI": "https://www.instructure.com/",
            "BASE_URL": "https://login.microsoftonline.com"
        }),
    );
    env.insert("COURSE_CREATION_SETTINGS".into(), course_creation_settings);
    let emoji_deny = match yget(root_settings, "emoji_deny_list") {
        Some(Yaml::Str(s)) => Value::String(s.clone()),
        _ => Value::Null,
    };
    env.insert("EMOJI_DENY_LIST".into(), emoji_deny);
    let alerts_data: Vec<Value> = if extras.has_alerts {
        let alert_rows = edb::list_alerts_for_context(pool, "Account", account_id).await?;
        let alert_ids: Vec<i64> = alert_rows.iter().map(|a| a.id).collect();
        let all_criteria = edb::load_alert_criteria(pool, &alert_ids).await?;
        let mut crit_by_alert: HashMap<i64, Vec<edb::AlertCriterionRow>> = HashMap::new();
        for c in all_criteria {
            if let Some(aid) = c.alert_id {
                crit_by_alert.entry(aid).or_default().push(c);
            }
        }
        let mut out_alerts = Vec::with_capacity(alert_rows.len());
        for a in &alert_rows {
            let crits = crit_by_alert.get(&a.id).map(Vec::as_slice).unwrap_or(&[]);
            out_alerts.push(super::alerts::alert_as_json(a, crits, &account_roles)?);
        }
        out_alerts
    } else {
        Vec::new()
    };
    env.insert(
        "ALERTS".into(),
        json!({ "data": alerts_data, "account_roles": account_roles_json }),
    );
    if nav_menu_ff {
        let links: Vec<_> = extras.nav_links.iter().map(|(id, label, url, course, account, user)| {
            json!({"type":"existing", "id":id, "label":label, "url":url,
                "placements":{"course_nav":course, "account_nav":account, "user_nav":user}})
        }).collect();
        env.insert("NAV_MENU_LINKS".into(), json!(links));
    }

    if account_id == shell.root.id {
        let show_feedback = canvas_db::settings::get(pool, "show_feedback_link")
            .await?
            .as_deref()
            == Some("true");
        let mut default_links = Vec::new();
        default_links.push(json!({
            "available_to": ["user", "student", "teacher", "admin", "observer", "unenrolled"],
            "text": "Search the Canvas Guides",
            "subtext": "Find answers to common questions.",
            "url": "https://community.instructure.com/en/all-guides",
            "type": "default",
            "id": "search_the_canvas_guides",
            "is_featured": true,
            "is_new": false,
            "feature_headline": "Little lost? Try here first!"
        }));
        if show_feedback {
            default_links.push(json!({
                "available_to": ["student"],
                "text": "Ask Your Instructor a Question",
                "subtext": "Questions are submitted to your instructor.",
                "url": "#teacher_feedback",
                "type": "default",
                "id": "instructor_question",
                "is_featured": false,
                "is_new": false,
                "feature_headline": ""
            }));
            default_links.push(json!({
                "available_to": ["user", "student", "teacher", "admin", "observer", "unenrolled"],
                "text": "Report a Problem",
                "subtext": "If Canvas misbehaves, tell us about it.",
                "url": "#create_ticket",
                "type": "default",
                "id": "report_a_problem",
                "is_featured": false,
                "is_new": false,
                "feature_headline": ""
            }));
        }
        if ada_chatbot_ff {
            default_links.push(json!({
                "available_to": ["user", "student", "teacher", "admin", "observer", "unenrolled"],
                "text": "Ask Panda Bot",
                "subtext": "Get instant help from our Virtual Assistant.",
                "url": "#ada_chatbot",
                "type": "default",
                "id": "ada_chatbot",
                "is_featured": false,
                "is_new": false,
                "feature_headline": ""
            }));
        }
        let help_name = ystr(yget(acct_settings, "help_link_name")).unwrap_or("Help");
        let help_icon = ystr(yget(acct_settings, "help_link_icon")).unwrap_or("help");
        env.insert("help_link_name".into(), json!(help_name));
        env.insert("help_link_icon".into(), json!(help_icon));
        let custom = crate::routes::chrome::account_help_links(account.settings.as_deref(), ada_chatbot_ff, show_feedback)?;
        env.insert("CUSTOM_HELP_LINKS".into(), Value::Array(custom.into_iter().map(Value::Object).collect()));
        env.insert("DEFAULT_HELP_LINKS".into(), Value::Array(default_links));
    }

    if is_root {
        let eap = resolve_inheritable_bool(&chain_settings, "early_access_program", false).value
            || can_manage_site;
        env.insert("EARLY_ACCESS_PROGRAM".into(), json!(eap));
    }

    let mut acct_env = Map::new();
    acct_env.insert("id".into(), json!(account_id.to_string()));
    acct_env.insert("site_admin".into(), json!(site_admin));
    acct_env.insert("root_account".into(), json!(is_root));
    if can_manage_quotas {
        acct_env.insert(
            "default_storage_quota_mb".into(),
            json!(effective_quota_mb(&chain, "course")),
        );
        acct_env.insert(
            "default_user_storage_quota_mb".into(),
            json!(effective_quota_mb(&chain, "user")),
        );
        acct_env.insert(
            "default_group_storage_quota_mb".into(),
            json!(effective_quota_mb(&chain, "group")),
        );
    }
    env.insert("ACCOUNT".into(), Value::Object(acct_env));
    if can_manage_settings {
        // `shared/_locale_warning`, inside the settings form
        env.insert("crowdsourced_locales".into(), json!(CROWDSOURCED_LOCALES));
    }
    let mut js_bundles = vec!["account_settings"];
    if can_manage_settings {
        js_bundles.push("locale");
    }
    let mut css_bundles = vec!["account_settings", "reports", "tinymce"];
    if can_manage_settings {
        css_bundles.push("locale");
    }
    // `slack_api_key[0..3]` then a `*` per further character, else "****"
    let slack_masked = (|| Ok(match yget(root_settings, "encrypted_slack_key") {
        Some(Yaml::Str(secret)) if slack_ff => {
            let salt = match yget(root_settings, "encrypted_slack_key_salt") {
                Some(Yaml::Str(s)) => s.as_str(),
                _ => return Err(Fallback::raised("ActionView::Template::Error", "iv must be 16 bytes caused by iv must be 16 bytes".into())),
            };
            let key = canvas_core::security::decrypt_password(
                secret,
                salt,
                "instructure_slack_encrypted_key",
                &req.ctx.app.encryption_keys,
            )
            .ok_or_else(|| Fallback::raised("ActionView::Template::Error", "iv must be 16 bytes caused by iv must be 16 bytes".into()))?;
            let chars: Vec<char> = key.chars().collect();
            if chars.len() > 4 {
                let shown: String = chars[..4].iter().collect();
                html_escape(&format!("{shown}{}", "*".repeat(chars.len() - 4)))
            } else {
                "****".to_string()
            }
        }
        None | Some(Yaml::Nil) => "****".to_string(),
        Some(_) if !slack_ff => "****".to_string(),
        Some(_) => return Err(Fallback::raised("ActionView::Template::Error", "iv must be 16 bytes caused by iv must be 16 bytes".into())),
    }))();
    let slack_masked = match slack_masked {
        Ok(value) => value,
        Err(e) => {
            crate::after_write::note_page(Page { env, js_bundles, css_bundles, ..Default::default() });
            return Err(e);
        }
    };
    if can_manage_settings && primary_settings_root && !site_admin {
        js_bundles.push("available_pronouns_list");
    }
    if can_manage_settings && !site_admin && is_root && can_manage_site {
        js_bundles.push("terms_of_service_modal");
    }
    if can_manage_settings && primary_settings_root && !site_admin {
        let pronouns: Vec<String> = match yget(acct_settings, "pronouns") {
            Some(Yaml::Array(arr)) if !arr.is_empty() => arr
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect(),
            _ => vec![
                "She/Her".into(),
                "He/Him".into(),
                "They/Them".into(),
            ],
        };
        env.insert("PRONOUNS_LIST".into(), json!(pronouns));
    }

    // The New Quizzes separators fieldset reads `settings[:provision]` only
    // behind this flag (and names `Account::SERVICE_IDS`, which Rails lacks)
    if !site_admin && ctx.can("manage_account_settings") && yget(root_settings, "provision").is_some_and(|v| !matches!(v, Yaml::Nil))
        && fe(sa_target.clone(), "new_quizzes_separators").await?
    {
        crate::after_write::note_page(Page { env, js_bundles, css_bundles, ..Default::default() });
        return Err(Fallback::raised("ActionView::Template::Error", "uninitialized constant Account::SERVICE_IDS caused by uninitialized constant Account::SERVICE_IDS".into()));
    }
    // ---- Build Tabs list ----
    let mut tabs: Vec<Value> = Vec::new();
    if can_manage_settings {
        tabs.push(json!({ "id": "settings", "title": "Settings", "contentMount": "tab-settings-mount" }));
    }
    if can_manage_quotas {
        tabs.push(json!({ "id": "quotas", "title": "Quotas", "contentMount": "tab-quotas-mount" }));
    }
    if can_manage_settings && ms_sync_ff {
        tabs.push(json!({ "id": "integrations", "title": "Integrations", "contentMount": "tab-integrations-mount" }));
    }
    if can_manage_settings && primary_settings_root && !site_admin {
        tabs.push(json!({ "id": "notifications", "title": "Notifications", "contentMount": "tab-notifications-mount" }));
    }
    tabs.push(json!({ "id": "users", "title": "Admins", "contentMount": "tab-users-mount" }));
    tabs.push(json!({ "id": "announcements", "title": "Announcements", "contentMount": "tab-announcements-mount" }));
    if can_read_reports {
        tabs.push(json!({ "id": "reports", "title": "Reports", "contentMount": "tab-reports-mount" }));
    }
    tabs.push(json!({ "id": "tools", "title": "Apps", "contentMount": "tab-tools-mount" }));
    if ybool(yget(root_settings, "enable_alerts"), false) && can_manage_interaction_alerts {
        tabs.push(json!({ "id": "alerts", "title": "Alerts", "contentMount": "tab-alerts-mount" }));
    }
    if can_view_ff {
        tabs.push(json!({ "id": "features", "title": "Feature Options", "contentMount": "tab-features-mount" }));
    }
    if site_admin && ctx.can("manage_internal_settings") {
        tabs.push(json!({ "id": "internal-settings", "title": "Internal Settings", "contentMount": "tab-internal-settings-mount" }));
    }
    if csp_ff && can_manage_settings && !site_admin {
        tabs.push(json!({ "id": "security", "title": "Security", "contentMount": "tab-security-mount" }));
    }
    if horizon_ff {
        tabs.push(json!({ "id": "canvas-career", "title": "Canvas Career", "contentMount": "tab-canvas-career-mount" }));
    }

    // ---- Render HTML content ----
    let mut out = String::with_capacity(32 * 1024);
    out.push_str(
        r#"<h1 class='screenreader-only'>Account Settings</h1>

<style type="text/css" media="screen">
  fieldset {
    margin: 2em 0;
  }
  fieldset.nested {
    margin-top: 0;
    margin-left: 20px;
  }
  legend{
    font-size: 1.1em;
  }
</style>
"#,
    );
    let tabs_props = serde_json::to_string(&json!({ "tabs": tabs })).unwrap_or_default();
    let _ = writeln!(
        out,
        r#"<div id="account_settings_tabs_mount" data-component="SettingsTabs" data-props="{}"></div>"#,
        html_esc(&tabs_props)
    );
    out.push_str("<div id=\"account_settings_tabs\" style=\"display: none;\">\n");

    // ---- Tab 1: Settings form ----
    let mut csrf_pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    let _ = getrandom::fill(&mut csrf_pad);
    let csrf_input = if req.ctx.csrf.protect {
        format!(
            "<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />",
            html_esc(&canvas_core::csrf::mask(&req.ctx.csrf.token, csrf_pad))
        )
    } else {
        String::new()
    };
    if can_manage_settings {
        let acct_name = account.name.as_deref().unwrap_or("");
        let _ = write!(
            out,
            r#"  <div  tabindex="0" id="tab-settings-mount">
    <h2 class="screenreader-only">Account Settings</h2>
    <form novalidate="novalidate" id="account_settings" class="account_settings" action="{base_url}/accounts/{account_param}" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" /><input type="hidden" name="_method" value="put" autocomplete="off" />{csrf_input}
      <fieldset>
        <legend>Account Settings</legend>
        <table class="formtable narrow">
          <tr>
            <td><label for="account_name">Account Name:</label></td>
            <td><input class="same-width-as-select" type="text" value="{name}" name="account[name]" id="account_name" /></td>
          </tr>
"#,
            base_url = html_esc(&base_url),
            name = html_esc(acct_name),
        );

        // Sub-account SIS ID
        if !is_root && ((account.sis_source_id.is_some() && root_read_sis) || root_manage_sis) {
            out.push_str("          <tr>\n            <td><label for=\"account_sis_source_id\">SIS ID:</label></td>\n            <td><span class=\"course_form\">");
            if root_manage_sis {
                if let Some(sis) = account.sis_source_id.as_deref() {
                    let _ = write!(
                        out,
                        r#"<input title="SIS ID" value="{}" type="text" name="account[sis_source_id]" id="account_sis_source_id" />"#,
                        html_esc(sis)
                    );
                } else {
                    out.push_str(
                        r#"<input title="SIS ID" type="text" name="account[sis_source_id]" id="account_sis_source_id" />"#,
                    );
                }
            } else {
                let sis = account.sis_source_id.as_deref().unwrap_or("");
                let _ = write!(out, r#"<span class="sis_source_id">{}</span>"#, html_esc(sis));
            }
            out.push_str("</span></td>\n          </tr>\n");
        }

        // Default Language
        let cur_locale = account.default_locale.as_deref().unwrap_or("");
        out.push_str(
            r#"          <tr>
            <td><label for="account_default_locale">Default Language:</label></td>
            <td>
              <select class="locale" name="account[default_locale]" id="account_default_locale"><option value="">Not set (defaults to English (United States))</option>
"#,
        );
        for &(code, label) in LOCALES {
            let sel = if cur_locale == code {
                r#" selected="selected""#
            } else {
                ""
            };
            let _ = writeln!(
                out,
                r#"<option{sel} value="{}">{}</option>"#,
                html_esc(code),
                html_esc(label)
            );
        }
        if out.ends_with('\n') {
            out.pop();
        }
        out.push_str(
            r#"</select>
              <i style="display: none;" class="locale-warning icon-warning" data-tooltip='{"tooltipClass":"popover", "position":"right"}'
                 data-html-tooltip-title="<div class='popover-title'>Crowdsourced Language</div><div class='popover-content'><p>
    The language you have selected was translated via crowdsourcing.
    Instructure has not reviewed or verified the accuracy of the translation, and accepts no responsibility for your use of this language setting. Please use at your own discretion.</p></div>">
              </i>
              <p class="aside">This will override any browser/OS language settings. Preferred languages can still be set at the course/user level.</p>
            </td>
          </tr>
"#,
        );

        if !site_admin {
        // Default Due Time
        let parent_ddt = if chain_settings.len() > 1 {
            resolve_inheritable_str(&chain_settings[1..], "default_due_time")
                .0
                .unwrap_or_else(|| "23:59:59".into())
        } else {
            "23:59:59".into()
        };
        let (cur_ddt, _, ddt_inherited) = resolve_inheritable_str(&chain_settings, "default_due_time");
        let selected_ddt = if cur_ddt.is_none() || ddt_inherited {
            "inherit".to_string()
        } else {
            cur_ddt.unwrap_or_else(|| "inherit".into())
        };
        let _ = write!(
            out,
            r#"          <tr>
            <td><label for="account_settings_default_due_time_value">Default Due Time:</label></td>
            <td>
              <select name="account[settings][default_due_time][value]" id="account_settings_default_due_time_value"><option{} value="inherit">Account default ({})</option>
"#,
            if selected_ddt == "inherit" { r#" selected="selected""# } else { "" },
            html_esc(&format_tiny_time(&parent_ddt)),
        );
        let mut due_times: Vec<String> = (1..=23).map(|h| format!("{h:02}:00:00")).collect();
        due_times.push("23:59:59".into());
        if selected_ddt != "inherit" && !due_times.contains(&selected_ddt) {
            due_times.push(selected_ddt.clone());
            due_times.sort();
        }
        for ts in &due_times {
            let sel = if *ts == selected_ddt {
                r#" selected="selected""#
            } else {
                ""
            };
            let _ = writeln!(
                out,
                r#"<option{sel} value="{ts}">{}</option>"#,
                html_esc(&format_tiny_time(ts))
            );
        }
        if out.ends_with('\n') {
            out.pop();
        }
        out.push_str(
            r#"</select>
                        <p class="aside">
                          This influences the user interface for setting due dates. It does not change the time due for any existing assignments.
                        </p>
            </td>
          </tr>
"#,
        );

        }
        // Primary root account settings
        if primary_settings_root {
            // `time_zone_attribute` reads back `rails_preferred_zone`
            let cur_tz = crate::time_parse::account_zone_name(account.default_time_zone.as_deref()).unwrap_or_default();
            out.push_str(
                r#"          <tr>
            <td><label for="account_default_time_zone">Default Time Zone:</label></td>
            <td>
              <select name="account[default_time_zone]" id="account_default_time_zone">"#,
            );
            for val in zone_options() {
                if val.is_empty() {
                    out.pop(); // separator follows the last preferred zone directly
                    out.push_str(r#"<option value="" disabled="disabled">-------------</option>"#);
                    out.push('\n');
                } else {
                    let sel = if cur_tz.as_str() == val {
                        r#" selected="selected""#
                    } else {
                        ""
                    };
                    let _ = writeln!(
                        out,
                        r#"<option{sel} value="{}">{}</option>"#,
                        html_esc(val),
                        html_esc(&crate::routes::calendar::tz::zone_label(val, now))
                    );
                }
            }
            out.pop();
            out.push_str("</select>\n            </td>\n          </tr>\n");

            if can_manage_site {
                let mfa = ystr(yget(acct_settings, "mfa_settings")).unwrap_or("disabled");
                out.push_str(
                    r#"          <tr>
            <td><label for="account_settings_mfa_settings">Multi-Factor Authentication:</label></td>
            <td>
              <select name="account[settings][mfa_settings]" id="account_settings_mfa_settings">"#,
                );
                for &(val, lbl) in &[
                    ("disabled", "Disabled"),
                    ("optional", "Optional"),
                    ("required_for_admins", "Required for Admins"),
                    ("required", "Required"),
                ] {
                    let sel = if mfa == val { r#" selected="selected""# } else { "" };
                    let _ = writeln!(out, r#"<option{sel} value="{val}">{lbl}</option>"#);
                }
                out.pop();
                out.push_str("</select>\n              <p>\n");
                render_checkbox(
                    &mut out,
                    "account[settings][mobile_qr_login_is_enabled]",
                    "account_settings_mobile_qr_login_is_enabled",
                    ybool(yget(acct_settings, "mobile_qr_login_is_enabled"), true),
                    false,
                    "",
                );
                out.push_str(r#" <label for="account_settings_mobile_qr_login_is_enabled">Allow logins to the mobile apps via the use of QR codes</label> </p> </td> </tr>"#);
                out.push('\n');
            }

            if !site_admin {
            // Self-enrollment
            let self_enr = ystr(yget(acct_settings, "self_enrollment"));
            out.push_str(
                r#"          <tr>
            <td><label for="account_settings_self_enrollment">Allow Self-Enrollment:</label></td>
            <td>
              <select name="account[settings][self_enrollment]" id="account_settings_self_enrollment">"#,
            );
            for &(val, lbl) in &[
                ("", "Never"),
                ("manually_created", "For Manually-Created Courses"),
                ("any", "For Any Courses"),
            ] {
                let sel = if self_enr == Some(val) { r#" selected="selected""# } else { "" };
                let _ = writeln!(out, r#"<option{sel} value="{val}">{lbl}</option>"#);
            }
            out.pop();
            out.push_str("</select>\n            </td>\n          </tr>\n");

            // Trusted referers
            // text_field with `value: nil` omits the attribute
            let tr = ystr(yget(acct_settings, "trusted_referers"))
                .map(|v| format!(r#"value="{}" "#, html_esc(v)))
                .unwrap_or_default();
            let _ = writeln!(
                out,
                r#"          <tr>
            <td><label for="account_settings_trusted_referers">Trusted HTTP Referers:</label></td>
            <td>
              <input {}class="same-width-as-select" placeholder="https://example.edu" type="text" name="account[settings][trusted_referers]" id="account_settings_trusted_referers" />
              <p class="aside">This is a comma separated list of URL&#39;s to trust.  Trusting any URL&#39;s in this list will bypass the CSRF token when logging in to Canvas.</p>
            </td>
          </tr>"#,
                tr
            );

            // Default Dashboard View
            let dash_view = ystr(yget(acct_settings, "default_dashboard_view"));
            out.push_str(
                r#"          <tr>
            <td><label for="account_settings_default_dashboard_view">Default View for Dashboard:</label></td>
            <td>
              <select name="account[settings][default_dashboard_view]" id="account_settings_default_dashboard_view">"#,
            );
            for &(val, lbl) in &[
                ("cards", "Card View"),
                ("activity", "Recent Activity"),
                ("planner", "List View"),
            ] {
                let sel = if dash_view == Some(val) { r#" selected="selected""# } else { "" };
                let _ = writeln!(out, r#"<option{sel} value="{val}">{lbl}</option>"#);
            }
            out.pop();
            out.push_str("</select>\n              <p class=\"aside\">");
            render_checkbox(
                &mut out,
                "account[settings][force_default_dashboard_view]",
                "account_settings_force_default_dashboard_view",
                false,
                false,
                "",
            );
            out.push_str(
                r#" <label for="account_settings_force_default_dashboard_view">Overwrite all users&#39; existing default dashboard preferences</label></p>
            </td>
          </tr>
"#,
            );

            // Boolean root-only checkboxes in table
            for &(key, default, label) in &[
                ("prevent_course_renaming_by_teachers", false, "Don't let teachers rename their courses"),
                ("prevent_course_availability_editing_by_teachers", false, "Don't let teachers modify course availability dates"),
                ("restrict_grading_scheme_editing_to_admins", false, "Don't let teachers modify grading schemes"),
                ("allow_sending_scores_in_emails", true, "Students can opt-in to receiving scores in email notifications"),
            ] {
                let name = format!("account[settings][{key}]");
                let id = format!("account_settings_{key}");
                out.push_str("          <tr> <td colspan=\"2\">");
                render_checkbox(&mut out, &name, &id, ybool(yget(acct_settings, key), default), false, "");
                let _ = writeln!(out, r#" <label for="{id}">{}</label> </td> </tr>"#, html_esc(label));
            }
            if can_manage_site {
                out.push_str("          <tr> <td colspan=\"2\">");
                render_checkbox(
                    &mut out,
                    "account[settings][include_students_in_global_survey]",
                    "account_settings_include_students_in_global_survey",
                    ybool(yget(acct_settings, "include_students_in_global_survey"), false),
                    false,
                    "",
                );
                out.push_str(r#" <label for="account_settings_include_students_in_global_survey">Include students in global surveys</label> </td> </tr>"#);
                out.push('\n');
            }
            out.push_str("          <tr> <td colspan=\"2\">");
            render_checkbox(
                &mut out,
                "account[settings][restrict_quiz_questions]",
                "account_settings_restrict_quiz_questions",
                ybool(yget(acct_settings, "restrict_quiz_questions"), false),
                false,
                "",
            );
            out.push_str(r#" <label for="account_settings_restrict_quiz_questions">Restrict students from viewing quiz questions after course end date</label> </td> </tr>"#);
            out.push('\n');
            }
        }

        if !site_admin {
        // Inheritable settings table rows
        render_inheritable_rows(
            &mut out,
            "restrict_student_future_view",
            "Restrict students from accessing courses before start date",
            "Lock this setting for sub-accounts and courses",
            resolve_inheritable_bool(&chain_settings, "restrict_student_future_view", false),
            None,
            true,
            false,
        );
        render_inheritable_rows(
            &mut out,
            "restrict_student_future_listing",
            "Restrict students from viewing future courses in enrollments list",
            "Lock this setting for sub-accounts",
            resolve_inheritable_bool(&chain_settings, "restrict_student_future_listing", false),
            Some("future_listing"),
            true,
            false,
        );
        render_inheritable_rows(
            &mut out,
            "restrict_student_past_view",
            "Restrict students from accessing courses after end date",
            "Lock this setting for sub-accounts and courses",
            resolve_inheritable_bool(&chain_settings, "restrict_student_past_view", false),
            None,
            true,
            false,
        );
        if rqd_ff {
            render_inheritable_rows(
                &mut out,
                "restrict_quantitative_data",
                "Restrict view of quantitative data",
                "Lock this setting for sub-accounts and courses",
                resolve_inheritable_bool(&chain_settings, "restrict_quantitative_data", false),
                None,
                true,
                true,
            );
        }
        render_inheritable_rows(
            &mut out,
            "lock_all_announcements",
            "Disable comments on announcements",
            "Lock this setting for sub-accounts and courses",
            resolve_inheritable_bool(&chain_settings, "lock_all_announcements", false),
            None,
            true,
            false,
        );
        render_inheritable_rows(
            &mut out,
            "conditional_release",
            "Mastery Paths",
            "Lock this setting for sub-accounts and courses",
            resolve_inheritable_bool(&chain_settings, "conditional_release", false),
            None,
            true,
            false,
        );
        if course_pace_ff {
            render_inheritable_rows(
                &mut out,
                "enable_course_paces",
                "Course pacing allowed",
                "Lock this setting for sub-accounts and courses",
                resolve_inheritable_bool(&chain_settings, "enable_course_paces", false),
                None,
                true,
                false,
            );
        }
        render_inheritable_rows(
            &mut out,
            "enable_offline_web_export",
            "Allow students to download course content and view offline",
            "",
            resolve_inheritable_bool(&chain_settings, "enable_offline_web_export", false),
            None,
            false,
            false,
        );
        render_inheritable_rows(
            &mut out,
            "usage_rights_required",
            "Copyright and license information must be provided for files before they are published.",
            "Lock this setting for sub-accounts and courses",
            resolve_inheritable_bool(&chain_settings, "usage_rights_required", false),
            None,
            true,
            false,
        );
        render_inheritable_rows(
            &mut out,
            "disable_rce_media_uploads",
            "Disable uploads to Canvas Media from the enhanced rich content editor",
            "",
            resolve_inheritable_bool(&chain_settings, "disable_rce_media_uploads", false),
            None,
            false,
            false,
        );
        if obs_appt_ff {
            let st1 = resolve_inheritable_bool(&chain_settings, "allow_observers_in_appointment_groups", false);
            out.push_str("          <tr> <td colspan=\"2\">\n");
            render_checkbox(
                &mut out,
                "account[settings][allow_observers_in_appointment_groups][value]",
                "account_settings_allow_observers_in_appointment_groups_value",
                st1.value,
                false,
                "",
            );
            out.push_str(r#" <label for="account_settings_allow_observers_in_appointment_groups_value">Allow observers to sign-up for appointments when enabled by the teacher</label> </td> </tr>"#);
            out.push('\n');
            let st2 = resolve_inheritable_bool(&chain_settings, "default_allow_observer_signup", false);
            out.push_str("          <tr> <td colspan=\"2\" class=\"sub_checkbox\">\n");
            render_checkbox(
                &mut out,
                "account[settings][default_allow_observer_signup][value]",
                "account_settings_default_allow_observer_signup_value",
                st2.value,
                false,
                "",
            );
            out.push_str(r#" <label for="account_settings_default_allow_observer_signup_value">Check &#39;Allow observers to sign-up&#39; by default when creating new appointment groups</label> </td> </tr>"#);
            out.push('\n');
        }
        if gb_names_ff {
            let st = resolve_inheritable_bool(&chain_settings, "allow_gradebook_show_first_last_names", false);
            out.push_str("          <tr> <td colspan=\"2\">\n");
            render_checkbox(
                &mut out,
                "account[settings][allow_gradebook_show_first_last_names][value]",
                "account_settings_allow_gradebook_show_first_last_names_value",
                st.value,
                false,
                "",
            );
            out.push_str(r#" <label for="account_settings_allow_gradebook_show_first_last_names_value">Allow gradebook users to view and export student first and last names in separate columns</label> </td> </tr>"#);
            out.push('\n');
        }
        if primary_settings_root {
            for &(key, default, label) in &[
                ("allow_additional_email_at_registration", false, "Allow users to submit an additional email at registration."),
                ("show_sections_in_course_tray", true, "Show Sections in Course Tray."),
                ("limit_personal_access_tokens", false, "Limit personal access token creation to Admins."),
                ("restrict_personal_access_tokens_from_students", false, "Restrict students and observers from creating personal access tokens."),
            ] {
                let name = format!("account[settings][{key}]");
                let id = format!("account_settings_{key}");
                out.push_str("          <tr> <td colspan=\"2\">\n");
                render_checkbox(&mut out, &name, &id, ybool(yget(acct_settings, key), default), false, "");
                let _ = writeln!(out, r#" <label for="{id}">{}</label> </td> </tr>"#, html_esc(label));
            }
        }
        }
        out.push_str("        </table>\n      </fieldset>\n");

        // Slack API Key
        if slack_ff {
            out.push_str(&format!(
                r#"      <fieldset>
        <legend>Slack Api Key</legend>
        <div><span>Current Slack Api Key:</span> <span id="current_slack_api_key">{slack_masked}</span></div>
        <label for="account_slack_slack_api_key">New Slack Api Key</label>
        <input placeholder="New Slack Api Key" value="" type="text" name="account[slack][slack_api_key]" id="account_slack_slack_api_key" />
      </fieldset>
"#,
            ));
        }

        // Personal Profile Settings
        if primary_settings_root {
            out.push_str("      <fieldset>\n        <legend>Personal Profile Settings</legend>\n");
            if can_manage_site {
                out.push_str("        <div>\n");
                render_checkbox(
                    &mut out,
                    "account[settings][enable_profiles]",
                    "account_settings_enable_profiles",
                    ybool(yget(acct_settings, "enable_profiles"), false),
                    false,
                    "",
                );
                out.push_str(r#" <label for="account_settings_enable_profiles">Enable Profiles</label> </div>"#);
                out.push('\n');
            }
            if !site_admin && is_root {
                let en_pron = ybool(yget(acct_settings, "enable_name_pronunciation"), false);
                out.push_str("        <div>\n");
                render_checkbox(
                    &mut out,
                    "account[settings][enable_name_pronunciation]",
                    "account_settings_enable_name_pronunciation",
                    en_pron,
                    false,
                    r#" class="element_toggler" aria-controls="name_pronunciation_options""#,
                );
                let _ = write!(
                    out,
                    r#" <label for="account_settings_enable_name_pronunciation">Enable name pronunciation</label>
          <div id="name_pronunciation_options" {}>
            <div style="font-size: 0.8em;">Limit name pronunciation editing by base role</div>
"#,
                    if en_pron { "" } else { "style='display:none;'" }
                );
                for &(key, label) in &[
                    ("allow_name_pronunciation_edit_for_admins", "Admin"),
                    ("allow_name_pronunciation_edit_for_teachers", "Course Admin (includes Teachers, TAs, and Designers)"),
                    ("allow_name_pronunciation_edit_for_students", "Student"),
                ] {
                    let name = format!("account[settings][{key}]");
                    let id = format!("account_settings_{key}");
                    out.push_str("            <div>\n");
                    render_checkbox(&mut out, &name, &id, ybool(yget(acct_settings, key), false), false, "");
                    let _ = writeln!(out, r#" <label for="{id}">{}</label> </div>"#, html_esc(label));
                }
                out.push_str("          </div>\n        </div>\n");
            }

            if !site_admin {
            let can_add_pron = ybool(yget(acct_settings, "can_add_pronouns"), false);
            render_checkbox(
                &mut out,
                "account[settings][can_add_pronouns]",
                "account_settings_can_add_pronouns",
                can_add_pron,
                false,
                r#" class="element_toggler" aria-controls="personal_pronouns_options""#,
            );
            let _ = write!(
                out,
                r#" <label for="account_settings_can_add_pronouns">Enable Personal Pronouns</label>
        <div id="personal_pronouns_options" {}>
          <div id="change_personal_pronouns"> "#,
                if can_add_pron { "" } else { "style='display:none;'" }
            );
            render_checkbox(
                &mut out,
                "account[settings][can_change_pronouns]",
                "account_settings_can_change_pronouns",
                ybool(yget(acct_settings, "can_change_pronouns"), true),
                false,
                "",
            );
            out.push_str(
                r#" <label for="account_settings_can_change_pronouns">Allow users to change their pronouns in Canvas</label> </div>
        </div>
"#,
            );

            }
            out.push_str("        <div>\n");
            render_checkbox(
                &mut out,
                "account[settings][users_can_edit_name]",
                "account_settings_users_can_edit_name",
                ybool(yget(acct_settings, "users_can_edit_name"), true),
                false,
                "",
            );
            out.push_str(r#" <label for="account_settings_users_can_edit_name">Users can edit their name</label> </div>"#);
            out.push('\n');

            let edit_prof = ybool(yget(acct_settings, "users_can_edit_profile"), true);
            out.push_str("        <div>\n");
            render_checkbox(
                &mut out,
                "account[settings][users_can_edit_profile]",
                "account_settings_users_can_edit_profile",
                edit_prof,
                false,
                r#" class="element_toggler" aria-controls="edit_profile_options""#,
            );
            let _ = write!(
                out,
                r#" <label for="account_settings_users_can_edit_profile">Users can edit their profile</label>
          <div id="edit_profile_options" {}>
"#,
                if edit_prof { "" } else { "style='display:none;'" }
            );
            for &(key, label) in &[
                ("users_can_edit_title", "Users can edit their title"),
                ("users_can_edit_bio", "Users can edit their bio"),
                ("users_can_edit_profile_links", "Users can edit their profile links"),
            ] {
                let name = format!("account[settings][{key}]");
                let id = format!("account_settings_{key}");
                out.push_str("            <div>\n");
                render_checkbox(&mut out, &name, &id, ybool(yget(acct_settings, key), true), false, "");
                let _ = writeln!(out, r#" <label for="{id}">{}</label> </div>"#, html_esc(label));
            }
            // Rails' template leaves the outer users_can_edit_profile <div> unclosed
            out.push_str("          </div>\n      </fieldset>\n");
        }

        // Content Privacy & Acceptable Use Policy (root && manage_site_settings)
        if !site_admin && is_root && can_manage_site {
            out.push_str("      <fieldset>\n        <legend>Content Privacy Settings</legend>\n");
            render_checkbox(
                &mut out,
                "account[settings][has_underage_users]",
                "account_settings_has_underage_users",
                ybool(yget(acct_settings, "has_underage_users"), false),
                false,
                "",
            );
            out.push_str(r#" <label for="account_settings_has_underage_users">This account has underage users</label>"#);
            out.push_str("\n      </fieldset>\n");

            let tos_type = tos_row
                .as_ref()
                .map(|t| t.terms_type.as_str())
                .unwrap_or("default");
            let tos_passive = tos_row.as_ref().is_some_and(|t| t.passive);
            out.push_str(
                r#"      <fieldset>
        <legend>Acceptable Use Policy</legend>
        <label for="account_terms_of_service_terms_type">License Type</label>
        <select name="account[terms_of_service][terms_type]" id="account_terms_of_service_terms_type">"#,
            );
            for &(val, lbl) in &[
                ("default", "Default"),
                ("custom", "Custom"),
                ("no_terms", "No Terms"),
            ] {
                let sel = if tos_type == val { r#" selected="selected""# } else { "" };
                let _ = writeln!(out, r#"<option{sel} value="{val}">{lbl}</option>"#);
            }
            out.pop();
            out.push_str("</select>\n        <br>\n");
            render_checkbox(
                &mut out,
                "account[terms_of_service][passive]",
                "account_terms_of_service_passive",
                tos_passive,
                false,
                "",
            );
            out.push_str(
                r#" <label for="account_terms_of_service_passive">Allow passive acceptance of Terms of Service</label>
      </fieldset>
      <div id="custom_tos_rce_container" style="display: none;">
        <textarea name="account[terms_of_service][content]"></textarea>
      </div>
      <div id="terms_of_service_preview_link"></div>
"#,
            );
        }

        // Impact settings (`Account.site_admin.grants_right?(@current_user, :manage)`)
        if sa_manage {
            let cur_impact = ystr(yget(acct_settings, "impact_account_type")).unwrap_or("account");
            out.push_str(
                r#"      <fieldset>
        <legend>Impact settings</legend>
          <table class="formtable narrow">
            <tr>
              <td><label for="account_settings_impact_account_type">Impact Account Type:</label></td>
              <td>
                <select name="account[settings][impact_account_type]" id="account_settings_impact_account_type">"#,
            );
            let (options, aside): (&[(&str, &str)], &str) = if is_root {
                (
                    &[("account", "Account (default)"), ("consortium", "Consortium")],
                    "Send the Salesforce ID as a partner account ID (oemAccountId). Use this for special cases like Impact purchased for a consortium.",
                )
            } else {
                (
                    &[("account", "Account (default)"), ("subaccount", "Sub-account")],
                    "Send a unique ID as a partner account ID (oemAccountId). Use this for special cases like Impact purchased for a single sub-account.",
                )
            };
            for &(val, lbl) in options {
                let sel = if cur_impact == val { r#" selected="selected""# } else { "" };
                let _ = write!(out, r#"<option{sel} value="{val}">{lbl}</option>"#);
                if val == "account" {
                    out.push('\n');
                }
            }
            let _ = write!(
                out,
                r#"</select>
                  <p class="aside">{aside}</p>
              </td>
            </tr>
          </table>
      </fieldset>
"#
            );
        }

        // Google Docs Domain
        if gdocs_ff && can_manage_site {
            let gd = ystr(yget(acct_settings, "google_docs_domain")).unwrap_or("");
            let _ = writeln!(
                out,
                r#"      <fieldset id="google-docs-domain">
        <legend>Allowed Google Docs Domain</legend>
        <label for="account_settings_google_docs_domain">Domain:</label>
        <input placeholder="gmail.com" value="{}" type="text" name="account[settings][google_docs_domain]" id="account_settings_google_docs_domain" />
      </fieldset>"#,
                html_esc(gd)
            );
        }

        if !site_admin {
        // Quiz IP Address Filters
        let ip_filters_json = match yget(acct_settings, "ip_filters") {
            Some(Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h)) => {
                let mut pairs: Vec<(String, String)> = h
                    .iter()
                    .filter_map(|(k, v)| {
                        let ks = match k {
                            Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                            _ => return None,
                        };
                        let vs = match v {
                            Yaml::Str(s) => s.clone(),
                            _ => String::new(),
                        };
                        Some((ks, vs))
                    })
                    .collect();
                pairs.sort_by(|a, b| a.0.cmp(&b.0));
                serde_json::to_string(&pairs).unwrap_or_else(|_| "[]".into())
            }
            _ => "[]".into(),
        };
        let _ = writeln!(
            out,
            r#"      <fieldset>
        <legend>Quiz IP Address Filters<span style="padding-left: 0.5rem" id="ip_filter_explainer_portal"></span></legend>
        <div id="account_settings_quiz_ip_filters" data-filters="{}">
          <div id="account_settings_quiz_ip_filters_data" style="display: none"></div>
        </div>
      </fieldset>"#,
            html_esc(&ip_filters_json)
        );
        }

        // Features fieldset
        let k5 = resolve_inheritable_bool(&chain_settings, "enable_as_k5_account", false);
        let k5_disabled = k5.locked && k5.inherited;
        let k5_font = resolve_inheritable_bool(&chain_settings, "use_classic_font_in_k5", false);
        out.push_str(
            r#"      <fieldset>
        <h2 class="screenreader-only">Features</h2>
        <legend>Features</legend>
        <div>
"#,
        );
        render_checkbox(
            &mut out,
            "account[settings][enable_as_k5_account][value]",
            "account_settings_enable_as_k5_account_value",
            k5.value,
            k5_disabled,
            "",
        );
        let _ = write!(
            out,
            r#" <label for="account_settings_enable_as_k5_account_value">Canvas for Elementary</label>
          <div id="k5_account_warning_message" class="account_settings__k5-help-text">
            <i class='icon-warning-borderless'></i>
            <div class="account_settings__k5-help-text-container">
              <p>
                    This setting significantly changes the Canvas experience for students and teachers.
                  </p>
                  <p>
                    To learn more about Canvas for Elementary, please refer to <a href="https://community.instructure.com/en/kb/articles/663780-what-is-canvas-for-elementary" target="_blank">our documentation</a>.
                  </p>
              <div>
                <span class="screenreader-only">Canvas for Elementary Font Selection</span>
                <input id="k5_font_disabled_radio" type="radio" value="false"{}{} name="account[settings][use_classic_font_in_k5][value]" />
                <label for="k5_font_disabled_radio" style="margin-bottom: 0;">Large Balsamiq Font</label>
                <br />
                <input id="k5_font_enabled_radio" type="radio" value="true"{}{} name="account[settings][use_classic_font_in_k5][value]" />
                <label for="k5_font_enabled_radio">Regular Lato Font</label>
              </div>
            </div>
          </div>
        </div>
"#,
            if !k5_font.value { r#" checked="checked""# } else { "" },
            if k5_disabled { r#" disabled="disabled""# } else { "" },
            if k5_font.value { r#" checked="checked""# } else { "" },
            if k5_disabled { r#" disabled="disabled""# } else { "" },
        );

        if !site_admin {
        // Differentiation Tags
        let diff_tags =
            resolve_inheritable_bool(&chain_settings, "allow_assign_to_differentiation_tags", false);
        let diff_disabled = diff_tags.locked && diff_tags.inherited;
        out.push_str("        <div>\n");
        render_checkbox(
            &mut out,
            "account[settings][allow_assign_to_differentiation_tags][value]",
            "account_settings_allow_assign_to_differentiation_tags_value",
            diff_tags.value,
            diff_disabled,
            "",
        );
        let _ = writeln!(
            out,
            r#" <label for="account_settings_allow_assign_to_differentiation_tags_value">Differentiation Tags</label>
          <div id="differentiation_tags_account_settings_warning_message" class="account_settings__diff-tags-help-text" data-diff-tags-originally-enabled="{}" style='display:none;'>
            <i class='icon-warning-borderless'></i>
            <div class="account_settings__diff-tags-help-text-container">
                    <p>
                      Disabling tags will block users who have used tags to assign content from being able to modify that content (assignments, modules, etc) until the differentiation tags have been converted to be assigned to individual students or assigning via tag has been removed from that content. For more details, please refer to <a href="https://community.canvaslms.com/t5/Differentiation-Tags/Differentiation-Tags-FAQ/ta-p/639336#toc-hId-278849060" target="_blank">our documentation</a>.
                    </p>
                  </div>
          </div>
          <div id="differentiation_tags_account_settings_description_message" class="account_settings__help-text">
                  Differentiation Tags allow instructors to organize students by tags for a more personalized learning experience.
                </div>"#,
            diff_tags.value
        );
        if !diff_disabled {
            out.push_str("          <div class=\"sub_checkbox\" style=\"margin-left: 20px;\">\n");
            render_checkbox(
                &mut out,
                "account[settings][allow_assign_to_differentiation_tags][locked]",
                "account_settings_allow_assign_to_differentiation_tags_locked",
                diff_tags.locked,
                false,
                "",
            );
            out.push_str(r#" <label for="account_settings_allow_assign_to_differentiation_tags_locked">Lock this setting for sub-accounts and courses</label> </div>"#);
            out.push('\n');
        }
        out.push_str("        </div>\n");
        }

        if limited_access_ff {
            out.push_str("        <div>\n");
            render_checkbox(
                &mut out,
                "account[settings][enable_limited_access_for_students]",
                "account_settings_enable_limited_access_for_students",
                ybool(yget(acct_settings, "enable_limited_access_for_students"), false),
                false,
                "",
            );
            out.push_str(r#" <label for="account_settings_enable_limited_access_for_students">Enable Limited Access for Students for this account</label> </div>"#);
            out.push('\n');
        }

        if primary_settings_root {
            if can_manage_site {
                for &(key, default, label) in &[
                    ("admins_can_change_passwords", false, "Password setting by admins"),
                    ("admins_can_view_notifications", false, "Admins can view notifications"),
                    ("enable_eportfolios", true, "ePortfolios"),
                ] {
                    if site_admin && key == "enable_eportfolios" {
                        continue;
                    }
                    let name = format!("account[settings][{key}]");
                    let id = format!("account_settings_{key}");
                    out.push_str("        <div>\n");
                    render_checkbox(&mut out, &name, &id, ybool(yget(acct_settings, key), default), false, "");
                    let _ = writeln!(out, r#" <label for="{id}">{}</label> </div>"#, html_esc(label));
                    if key == "admins_can_view_notifications" {
                        out.push_str("        <!-- The 'Prefer Office 365 file viewer' setting is disabled until we can get it working. See Content team. -->\n        <!-- <div>\n");
                        render_checkbox(
                            &mut out,
                            "account[settings][canvadocs_prefer_office_online]",
                            "account_settings_canvadocs_prefer_office_online",
                            ybool(yget(acct_settings, "canvadocs_prefer_office_online"), false),
                            false,
                            "",
                        );
                        out.push_str(" <label for=\"account_settings_canvadocs_prefer_office_online\">Prefer Office 365 file viewer</label>\n        </div> -->\n");
                    }
                }
                if !site_admin && !new_sis_ff {
                    out.push_str("        <div id=\"old_sis_integrations\">\n");
                    render_checkbox(
                        &mut out,
                        "account[allow_sis_import]",
                        "account_allow_sis_import",
                        account.allow_sis_import.unwrap_or(false),
                        false,
                        "",
                    );
                    out.push_str(r#" <label for="account_allow_sis_import">SIS imports</label> </div>"#);
                    out.push_str("\n        <div>\n");
                    render_checkbox(
                        &mut out,
                        "account[settings][include_integration_ids_in_gradebook_exports]",
                        "account_settings_include_integration_ids_in_gradebook_exports",
                        ybool(yget(acct_settings, "include_integration_ids_in_gradebook_exports"), false),
                        false,
                        "",
                    );
                    out.push_str(r#" <label for="account_settings_include_integration_ids_in_gradebook_exports">Include Integration IDs in the gradebook exports</label> </div>"#);
                    out.push('\n');
                }
                for &(key, default, label) in &[
                    ("allow_invitation_previews", false, "Invitation Previews"),
                    ("enable_alerts", false, "Alerts (beta)"),
                ] {
                    if site_admin {
                        break;
                    }
                    let name = format!("account[settings][{key}]");
                    let id = format!("account_settings_{key}");
                    out.push_str("        <div>\n");
                    render_checkbox(&mut out, &name, &id, ybool(yget(acct_settings, key), default), false, "");
                    let _ = writeln!(out, r#" <label for="{id}">{}</label> </div>"#, html_esc(label));
                }
                out.push_str("        <div id=\"global_includes_warning_message_wrapper\">\n");
                render_checkbox(
                    &mut out,
                    "account[settings][global_includes]",
                    "account_settings_global_includes",
                    ybool(yget(acct_settings, "global_includes"), false),
                    false,
                    "",
                );
                out.push_str(concat!(
                    r#" <label for="account_settings_global_includes">Custom CSS/JavaScript overrides</label>"#,
                    "\n<div id=\"global_includes_warning_message\" class=\"account_settings__help-text\">\n<p>\n",
                    "Custom CSS and Javascript may cause accessibility issues or conflicts with future Canvas updates!\n</p>\n<p>\n",
                    "Before implementing custom CSS or Javascript,\nplease refer to <a href=\"https://community.canvaslms.com/t5/Admin-Guide/How-do-I-upload-custom-JavaScript-and-CSS-files-to-an-account/ta-p/253\" target=\"_blank\"> our documentation</a>.\n</p>\n</div>\n</div>",
                ));
                out.push('\n');
                for &(key, default, label, wrapper_id) in &[
                    ("show_scheduler", false, "Enable Scheduler", Some("show_scheduler_checkbox")),
                    ("limit_parent_app_web_access", false, "Limit access to Canvas web from the Canvas Parent app", None),
                    ("suppress_assignments", false, "Allow assignments to be suppressed", None),
                ] {
                    let name = format!("account[settings][{key}]");
                    let id = format!("account_settings_{key}");
                    if let Some(wid) = wrapper_id {
                        let _ = writeln!(out, "        <div id=\"{wid}\">");
                    } else {
                        out.push_str("        <div>\n");
                    }
                    render_checkbox(&mut out, &name, &id, ybool(yget(acct_settings, key), default), false, "");
                    let _ = writeln!(out, r#" <label for="{id}">{}</label> </div>"#, html_esc(label));
                }
            }

            // sub_account_includes
            out.push_str("        <div>\n");
            render_checkbox(
                &mut out,
                "account[settings][sub_account_includes]",
                "account_settings_sub_account_includes",
                ybool(yget(acct_settings, "sub_account_includes"), false),
                false,
                "",
            );
            out.push_str(r#" <label for="account_settings_sub_account_includes">Let sub-accounts use the Theme Editor to customize their own branding</label> </div>"#);
            out.push('\n');

            if has_canvas_auth {
                out.push_str("        <div>\n");
                render_checkbox(
                    &mut out,
                    "account[settings][open_registration]",
                    "account_settings_open_registration",
                    ybool(yget(acct_settings, "open_registration"), false),
                    false,
                    "",
                );
                out.push_str(r#" <label for="account_settings_open_registration">Open Registration</label>"#);
                if has_delegated_auth {
                    let _ = write!(
                        out,
                        r#" <button data-url="{base_url}/login/canvas" type="button" class="Button Button--icon-action open_registration_delegated_warning_btn"><span class="screenreader-only">Warning about Open Registration</span></button><div id="open_registration_mount"></div>"#,
                        base_url = html_esc(&base_url)
                    );
                }
                out.push_str(" </div>\n");
            }

            if inbox_settings_ff {
                let sig_on = ybool(yget(acct_settings, "enable_inbox_signature_block"), false);
                let auto_on = ybool(yget(acct_settings, "enable_inbox_auto_response"), false);
                out.push_str("        <table><tr> <td colspan=\"2\">");
                render_checkbox(
                    &mut out,
                    "account[settings][enable_inbox_signature_block]",
                    "account_settings_enable_inbox_signature_block",
                    sig_on,
                    false,
                    "",
                );
                out.push_str(r#" <label for="account_settings_enable_inbox_signature_block">Enable Inbox Signature Block</label> </td> </tr><tr> <td colspan="2" class="sub_checkbox">"#);
                render_checkbox(
                    &mut out,
                    "account[settings][disable_inbox_signature_block_for_students]",
                    "account_settings_disable_inbox_signature_block_for_students",
                    ybool(yget(acct_settings, "disable_inbox_signature_block_for_students"), false),
                    !sig_on,
                    "",
                );
                out.push_str(r#" <label for="account_settings_disable_inbox_signature_block_for_students">Disable Inbox Signature Block for Students</label> </td> </tr><tr> <td colspan="2">"#);
                render_checkbox(
                    &mut out,
                    "account[settings][enable_inbox_auto_response]",
                    "account_settings_enable_inbox_auto_response",
                    auto_on,
                    false,
                    "",
                );
                out.push_str(r#" <label for="account_settings_enable_inbox_auto_response">Enable Inbox Auto Response</label> </td> </tr><tr> <td colspan="2" class="sub_checkbox">"#);
                render_checkbox(
                    &mut out,
                    "account[settings][disable_inbox_auto_response_for_students]",
                    "account_settings_disable_inbox_auto_response_for_students",
                    ybool(yget(acct_settings, "disable_inbox_auto_response_for_students"), false),
                    !auto_on,
                    "",
                );
                out.push_str(r#" <label for="account_settings_disable_inbox_auto_response_for_students">Disable Inbox Auto Response for Students</label> </td> </tr></table>"#);
                out.push('\n');
            }

            for &(key, default, label) in &[
                ("users_can_edit_comm_channels", true, "Users can edit their communication channels"),
                ("edit_institution_email", true, "Users can delete their institution-assigned email address"),
                ("author_email_in_notifications", false, "Show the email address of sender for user interaction Notifications"),
                ("enable_course_catalog", false, "Show a searchable list of courses in this root account with the \"Include this course in the public course index\" flag enabled."),
                ("enable_push_notifications", true, "Enable push notifications to mobile devices"),
                ("kill_joy", false, "Remove hidden game from 404 page"),
            ] {
                if site_admin && key == "kill_joy" {
                    continue;
                }
                let name = format!("account[settings][{key}]");
                let id = format!("account_settings_{key}");
                out.push_str("        <div>\n");
                render_checkbox(&mut out, &name, &id, ybool(yget(acct_settings, key), default), false, "");
                let _ = writeln!(out, r#" <label for="{id}">{}</label> </div>"#, html_esc(label));
            }
        }

        if can_manage_site {
            out.push_str("        <div>\n");
            render_checkbox(
                &mut out,
                "account[settings][enable_turnitin]",
                "account_settings_enable_turnitin",
                ybool(yget(acct_settings, "enable_turnitin"), false),
                false,
                "",
            );
            out.push_str(r#" <label for="account_settings_enable_turnitin">Turnitin</label> </div>"#);
            out.push('\n');
        }

        // Services exposed as :setting (avatars, and account_survey_notifications if manage_site_settings)
        if can_manage_site {
            out.push_str("        <div>\n");
            render_checkbox(
                &mut out,
                "account[services][account_survey_notifications]",
                "account_services_account_survey_notifications",
                service_enabled(account.allowed_services.as_deref(), "account_survey_notifications"),
                false,
                "",
            );
            out.push_str(r#" <label for="account_services_account_survey_notifications">Account Surveys </label> </div>"#);
            out.push('\n');
        }
        out.push_str("        <div>\n");
        render_checkbox(
            &mut out,
            "account[services][avatars]",
            "account_services_avatars",
            service_enabled(account.allowed_services.as_deref(), "avatars"),
            false,
            "",
        );
        out.push_str(r#" <label for="account_services_avatars">User Avatars </label> </div>"#);
        out.push('\n');
        if primary_settings_root {
            out.push_str(r#"        <div id="account_settings_gravatar_checkbox"> <input type="hidden" name="account[settings][enable_gravatar]" id="hidden_account_settings_enable_gravatar" value="0" autocomplete="off" /> "#);
            let grav = ybool(yget(acct_settings, "enable_gravatar"), true);
            let _ = write!(
                out,
                r#"<input type="checkbox" name="account[settings][enable_gravatar]" id="account_settings_enable_gravatar" value="1"{} /> <label for="account_settings_enable_gravatar">Enable Gravatar</label> </div>"#,
                if grav { r#" checked="checked""# } else { "" }
            );
            out.push('\n');
        }
        out.push_str("      </fieldset>\n");

        // Suppress Notifications
        if !site_admin && primary_settings_root {
            let cats = adb::notification_categories(pool).await?;
            let mut cat_objs: Vec<Value> = cats
                .into_iter()
                .map(|c| {
                    let slug = c.to_ascii_lowercase().replace(' ', "_");
                    json!({ "slug": slug, "displayName": c })
                })
                .collect();
            cat_objs.sort_by(|a, b| {
                a.get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .cmp(b.get("displayName").and_then(Value::as_str).unwrap_or(""))
            });
            let sup_val: Value = match yget(acct_settings, "suppress_notifications") {
                Some(Yaml::Bool(b)) => Value::Bool(*b),
                Some(Yaml::Array(arr)) if !arr.is_empty() => Value::Array(
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| Value::String(s.to_string())))
                        .collect(),
                ),
                _ => Value::Bool(false),
            };
            let sup_json = serde_json::to_string(&json!({
                "suppressNotifications": sup_val,
                "notificationCategories": cat_objs
            }))
            .unwrap_or_default();
            let _ = writeln!(
                out,
                r#"      <fieldset id="suppress_notifications_settings">
        <h2 class="screenreader-only">Suppress Notifications</h2>
        <legend>Suppress Notifications</legend>
        <div id="suppress-notifications-mount" data-values="{}"></div>
      </fieldset>"#,
                html_esc(&sup_json)
            );
        }

        if !site_admin {
        // SIS Integration Settings
        if new_sis_ff {
            let sis_name = ystr(yget(acct_settings, "sis_name")).unwrap_or("");
            let _ = write!(
                out,
                r#"      <fieldset id="sis_integration_settings">
        <legend>SIS Integration Settings</legend>
        <label for="account_sis_name">If you wish, you can rename &quot;SIS&quot; to something more familiar to your staff</label>
        <div class="sis-name">
          <label for="account_settings_sis_name">SIS friendly name</label>
          <input value="{}" maxlength="255"{} type="text" name="account[settings][sis_name]" id="account_settings_sis_name" />
        </div>
        <div>"#,
                html_esc(sis_name),
                if !is_root { r#" disabled="disabled""# } else { "" }
            );
            render_checkbox(
                &mut out,
                "account[allow_sis_import]",
                "account_allow_sis_import",
                account.allow_sis_import.unwrap_or(false),
                false,
                "",
            );
            out.push_str(r#" <label for="account_allow_sis_import">SIS imports</label> </div><div>"#);
            render_checkbox(
                &mut out,
                "account[settings][include_integration_ids_in_gradebook_exports]",
                "account_settings_include_integration_ids_in_gradebook_exports",
                ybool(yget(acct_settings, "include_integration_ids_in_gradebook_exports"), false),
                false,
                "",
            );
            out.push_str(r#" <label for="account_settings_include_integration_ids_in_gradebook_exports">Include Integration IDs in the gradebook exports.</label> </div>"#);
            if post_grades_allowed {
                let sis_sync = resolve_inheritable_bool(&chain_settings, "sis_syncing", false);
                let sync_locked_subs = sis_sync.locked && sis_sync.inherited;
                out.push_str("        <div>\n");
                render_checkbox(
                    &mut out,
                    "account[settings][sis_syncing][value]",
                    "account_settings_sis_syncing_value",
                    sis_sync.value,
                    sync_locked_subs,
                    r#" aria-controls="account_settings_sis_syncing_value_settings""#,
                );
                out.push_str(
                    r#" <label for="account_settings_sis_syncing_value">SIS syncing</label> </div>
        <fieldset id="account_settings_sis_syncing_value_settings" class="nested" style="display: none;">
          <legend class="screenreader-only">Additional settings for SIS syncing</legend>
          <div>"#,
                );
                render_checkbox(
                    &mut out,
                    "account[settings][sis_syncing][locked]",
                    "account_settings_sis_syncing_locked",
                    sis_sync.locked,
                    sync_locked_subs,
                    "",
                );
                out.push_str(r#" <label for="account_settings_sis_syncing_locked">Lock this setting for sub-accounts</label> </div>"#);
                // `Assignment.sis_grade_export_enabled?(@account)`
                if sis_grade_export {
                    let def_exp = resolve_inheritable_bool(&chain_settings, "sis_default_grade_export", false);
                    let def_dis = sync_locked_subs || (def_exp.locked && def_exp.inherited);
                    out.push_str("          <div>\n");
                    render_checkbox(
                        &mut out,
                        "account[settings][sis_default_grade_export][value]",
                        "account_settings_sis_default_grade_export_value",
                        def_exp.value,
                        def_dis,
                        r#" aria-controls="account_settings_sis_default_grade_export_value_settings""#,
                    );
                    out.push_str(r#" <label for="account_settings_sis_default_grade_export_value">Default SIS Sync for assignments, quizzes, grade discussion</label> </div>"#);

                    let req_due = resolve_inheritable_bool(&chain_settings, "sis_require_assignment_due_date", false);
                    let req_dis = sync_locked_subs || (req_due.locked && req_due.inherited);
                    out.push_str("          <div>\n");
                    render_checkbox(
                        &mut out,
                        "account[settings][sis_require_assignment_due_date][value]",
                        "account_settings_sis_require_assignment_due_date_value",
                        req_due.value,
                        req_dis,
                        "",
                    );
                    out.push_str(r#" <label for="account_settings_sis_require_assignment_due_date_value">Require assignment due date</label> </div>"#);

                    let name_len = resolve_inheritable_bool(&chain_settings, "sis_assignment_name_length", false);
                    let nl_dis = sync_locked_subs || (name_len.locked && name_len.inherited);
                    let (nl_input, _, _) = resolve_inheritable_str(&chain_settings, "sis_assignment_name_length_input");
                    out.push_str("          <div>\n");
                    render_checkbox(
                        &mut out,
                        "account[settings][sis_assignment_name_length][value]",
                        "account_settings_sis_assignment_name_length_value",
                        name_len.value,
                        nl_dis,
                        r#" aria-controls="account_settings_sis_assignment_name_length_value_settings""#,
                    );
                    let _ = write!(
                        out,
                        r#" <label for="account_settings_sis_assignment_name_length_value">Limit assignment names lengths (max 255)</label> </div>
          <fieldset id="account_settings_sis_assignment_name_length_value_settings" class="nested sis_name_length_nested_cleanup">
            <div class="name-length-wrapper">
              <label for="account_settings_sis_assignment_name_length_input_value">Characters</label>
              <input type="number" value="{}" class="small-input" max="255" min="0"{} placeholder="255" name="account[settings][sis_assignment_name_length_input][value]" id="account_settings_sis_assignment_name_length_input_value" />
            </div>
          </fieldset>"#,
                        html_esc(nl_input.as_deref().unwrap_or("")),
                        if nl_dis { r#" disabled="disabled""# } else { "" }
                    );
                }
                out.push_str("        </fieldset>\n");
            }
            out.push_str("      </fieldset>\n");
        } else {
            if can_manage_site && primary_settings_root {
                let tok_attr = ystr(yget(acct_settings, "sis_app_token"))
                    .map(|v| format!(r#"value="{}" "#, html_esc(v)))
                    .unwrap_or_default();
                let url_attr = ystr(yget(acct_settings, "sis_app_url"))
                    .map(|v| format!(r#"value="{}" "#, html_esc(v)))
                    .unwrap_or_default();
                let _ = writeln!(
                    out,
                    r#"      <fieldset id="add_sis_app_token">
        <h2 class="screenreader-only">SIS Agent Token Authentication</h2>
        <legend>SIS Agent Token Authentication</legend>
        <p style="font-size: 0.9em;">This will allow you to authenticate Canvas for posting grades to SIS</p>
        <table class="formtable">
          <tr> <td><label for="account_settings_sis_app_token">SIS Agent Token:</label></td> <td><input {tok_attr}type="text" name="account[settings][sis_app_token]" id="account_settings_sis_app_token" /></td> </tr>
          <tr> <td><label for="account_settings_sis_app_url">SIS App URL:</label></td> <td><input {url_attr}type="text" name="account[settings][sis_app_url]" id="account_settings_sis_app_url" /></td> </tr>
        </table>
      </fieldset>"#,
                );
            }
            if sis_grade_export {
                let def_exp = resolve_inheritable_bool(&chain_settings, "sis_default_grade_export", false);
                out.push_str("      <fieldset id=\"sis_grade_export_settings\"><legend>SIS Grade Export Settings</legend><table class=\"formtable\">\n");
                render_inheritable_rows(
                    &mut out,
                    "sis_default_grade_export",
                    "\"Sync Grades to SIS\" checkbox is enabled by default for assignments, graded discussions, and quizzes",
                    "Lock this setting for sub-accounts",
                    def_exp,
                    None,
                    true,
                    false,
                );
                out.push_str("      </table></fieldset>\n");
            }
        }
        if new_sis_ff && can_manage_site && primary_settings_root {
            let tok = ystr(yget(acct_settings, "sis_app_token")).unwrap_or("");
            let url = ystr(yget(acct_settings, "sis_app_url")).unwrap_or("");
            let _ = writeln!(
                out,
                r#"      <fieldset id="add_sis_app_token">
        <h2 class="screenreader-only">SIS Agent Token Authentication</h2>
        <legend>SIS Agent Token Authentication</legend>
        <p style="font-size: 0.9em;">This will allow you to authenticate Canvas for posting grades to SIS</p>
        <table class="formtable">
          <tr> <td><label for="account_settings_sis_app_token">SIS Agent Token:</label></td> <td><input value="{}" type="text" name="account[settings][sis_app_token]" id="account_settings_sis_app_token" /></td> </tr>
          <tr> <td><label for="account_settings_sis_app_url">SIS App URL:</label></td> <td><input value="{}" type="text" name="account[settings][sis_app_url]" id="account_settings_sis_app_url" /></td> </tr>
        </table>
      </fieldset>"#,
                html_esc(tok),
                html_esc(url)
            );
        }
        }

        if primary_settings_root && !site_admin {
            out.push_str("      <div id=\"custom_help_link_settings\"></div>\n");
        }
        if nav_menu_ff {
            out.push_str("      <div id=\"nav_menu_links_settings\"></div>\n");
        }

        if !site_admin {
        // Similarity Detection Platform
        let pledge = extras.turnitin_pledge.as_deref().unwrap_or("");
        let orig = extras.turnitin_originality.as_deref();
        let _ = write!(
            out,
            r#"      <fieldset id="turnitin_settings">
        <legend>Similarity Detection Platform</legend>
        <table class="formtable narrow">
          <tr>
            <td><label for="account_turnitin_pledge">Similarity Pledge:</label></td>
            <td>
              <span style="font-size: 0.9em;">
                    students must check a box acknowledging that they agree with this pledge
                  </span>
                  <textarea style="width: 90%; height: 50px;" name="account[turnitin_pledge]" id="account_turnitin_pledge">
{}</textarea>
            </td>
          </tr>
          <tr>
            <td><label for="account_turnitin_originality">Students can see originality score</label></td>
            <td>
              <select name="account[turnitin_originality]" id="account_turnitin_originality">"#,
            html_esc(pledge)
        );
        let mut choices = Vec::new();
        if !is_root {
            choices.push(("", "Use parent account setting"));
        }
        choices.extend([
            ("immediate", "Immediately"),
            ("after_grading", "After the assignment is graded"),
            ("after_due_date", "After the Due Date"),
            ("never", "Never"),
        ]);
        let options = choices.iter().map(|&(val, lbl)| {
            let sel = if orig == Some(val) { r#" selected="selected""# } else { "" };
            format!(r#"<option{sel} value="{val}">{lbl}</option>"#)
        }).collect::<Vec<_>>().join("\n");
        out.push_str(&options);
        out.push_str("</select>\n            </td>\n          </tr>\n        </table>\n      </fieldset>\n");
        if ybool(yget(acct_settings, "enable_turnitin"), false) {
            let full = adb::find_account_full(pool, account_id).await?.ok_or(Fallback::NOT_FOUND)?;
            let secret = match (full.turnitin_crypted_secret, full.turnitin_salt) {
                (Some(ciphertext), Some(salt)) => Some(canvas_core::security::decrypt_password(
                    &ciphertext, &salt, "instructure_turnitin_secret_shared", &req.ctx.app.encryption_keys,
                ).ok_or_else(|| Fallback::raised("ActionView::Template::Error", "bad decrypt".into()))?),
                _ => None,
            };
            let input_value = |text: Option<&str>| text.map(|v| format!(r#" value="{}""#, html_esc(v))).unwrap_or_default();
            let _ = write!(out, include_str!("turnitin_settings.html"),
                account_param = account_param, options = options,
                account_id_value = input_value(full.turnitin_account_id.as_deref()),
                host_value = input_value(full.turnitin_host.as_deref()),
                secret_value = input_value(secret.as_deref()),
                comments = html_esc(full.turnitin_comments.as_deref().unwrap_or_default()));
        }
        }

        if emoji_allowed {
            out.push_str("      <div id=\"emoji-deny-list\"></div>\n");
        }

        // Enabled Web Services
        if primary_settings_root {
            out.push_str(
                r#"      <fieldset>
        <h2 class="screenreader-only">Enabled Web Services</h2>
        <legend>Enabled Web Services</legend>
        <div>
"#,
            );
            render_checkbox(
                &mut out,
                "account[services][google_docs_previews]",
                "account_services_google_docs_previews",
                service_enabled(account.allowed_services.as_deref(), "google_docs_previews"),
                false,
                "",
            );
            out.push_str(
                r#" <label for="account_services_google_docs_previews">Google Docs Preview </label> </div>
            <div style="display:none;">
              <!-- put all of the helpful dialogs describing what each service does in here
                   the magic is in giving it an id of "<name_of_service>_help_dialog" and class="service_help_dialog" -->
              <div class="service_help_dialog" title="About Google Docs Previews" id="google_docs_previews_help_dialog">
                <p>Google Docs Previews allow users to view documents from
within Canvas, rather than having to download them and
open the corresponding program (e.g. Word or Excel).</p>

<p>Google Docs Previews can also render file types
not supported by the Canvas document previewer.</p>

<p>By using this service you
acknowledge that you have read and agreed to the
<a href="https://www.google.com/drive/terms-of-service">Google Docs Viewer Terms of Service</a>.</p>
              </div>
        </div>
      </fieldset>
      <div id="service_mount"></div>
"#,
            );
        }

        // Course Template
        let can_del_or_edit_tpl =
            ctx.can("delete_course_template") || ctx.can("edit_course_template");
        let can_edit_tpl = ctx.can("edit_course_template");
        out.push_str(
            r#"      <fieldset>
        <h2 class="screenreader-only">Course Template</h2>
        <legend>Course Template</legend>
        <select name="account[course_template_id]" id="account_course_template_id">"#,
        );
        if is_root {
            let dis = if account.course_template_id.is_some() && !can_del_or_edit_tpl {
                r#" disabled="disabled""#
            } else {
                ""
            };
            let sel = if account.course_template_id.is_none() {
                r#" selected="selected""#
            } else {
                ""
            };
            let _ = writeln!(out, r#"<option{sel}{dis} value="">No Template Selected</option>"#);
        } else {
            let dis = if account.course_template_id != Some(0) && !can_del_or_edit_tpl {
                r#" disabled="disabled""#
            } else {
                ""
            };
            let sel_nil = if account.course_template_id.is_none() {
                r#" selected="selected""#
            } else {
                ""
            };
            let sel_zero = if account.course_template_id == Some(0) {
                r#" selected="selected""#
            } else {
                ""
            };
            let _ = writeln!(out, r#"<option{sel_nil}{dis} value="">Inherit (No Template Selected)</option>"#);
            let _ = writeln!(out, r#"<option{sel_zero}{dis} value="0">No Template Selected</option>"#);
        }
        for (tid, tname) in &extras.template_courses {
            let sel = if account.course_template_id == Some(*tid) {
                r#" selected="selected""#
            } else {
                ""
            };
            let dis = if !can_edit_tpl && account.course_template_id != Some(*tid) {
                r#" disabled="disabled""#
            } else {
                ""
            };
            let _ = writeln!(
                out,
                r#"<option{sel}{dis} value="{tid}">{}</option>"#,
                html_esc(tname)
            );
        }
        out.pop();
        out.push_str(
            r#"</select>
        <p><label for="account_course_template_id">The selected course template will be used for all new courses</label></p>
      </fieldset>
"#,
        );

        // Who Can Create New Courses
        if primary_settings_root && !site_admin {
            out.push_str(
                r#"      <fieldset>
        <h2 class="screenreader-only">Who Can Create New Courses</h2>
        <legend>Who Can Create New Courses</legend>
"#,
            );
            if create_subaccount_picker_ff {
                out.push_str("        <div id=\"course_creation_settings\"></div>\n");
            } else {
                out.push_str("        <div style=\"font-size: 0.8em;\">(Account Administrators can always create courses)</div>\n");
                for &(key, label) in &[
                    ("teachers_can_create_courses", "Teachers"),
                    ("students_can_create_courses", "Students"),
                    ("no_enrollments_can_create_courses", "Users with no enrollments"),
                ] {
                    let name = format!("account[settings][{key}]");
                    let id = format!("account_settings_{key}");
                    out.push_str("        <div>\n");
                    render_checkbox(&mut out, &name, &id, ybool(yget(acct_settings, key), false), false, "");
                    let _ = writeln!(out, r#" <label for="{id}">{label}</label> </div>"#);
                }
            }
            out.push_str("      </fieldset>\n");
        }

        // Smart Alerts
        if smart_alerts_ff && can_manage_alerts {
            let thresh = ystr(yget(acct_settings, "smart_alerts_threshold")).unwrap_or("36");
            out.push_str(
                r#"      <fieldset>
        <h2 class="screenreader-only">Smart Assignment Alerts</h2>
        <legend>Smart Assignment Alerts</legend>
        <table class="formtable narrow"><tr><td><label for="smart_alerts_threshold">Hours (from due date) before students are alerted</label></td><td><select name="account[settings][smart_alerts_threshold]" id="account_settings_smart_alerts_threshold">
"#,
            );
            for &v in &["12", "24", "36", "48"] {
                let sel = if thresh == v { r#" selected="selected""# } else { "" };
                let _ = writeln!(out, r#"<option{sel} value="{v}">{v}</option>"#);
            }
            out.pop();
            out.push_str("</select></td></tr></table>\n      </fieldset>\n");
        }

        out.push_str(
            r#"      <footer class="sticky-footer">
        <div class="form-actions-sticky-footer">
          <button type="submit" class="Button Button--primary">Update Settings</button>
        </div>
      </footer>
    </form>
  </div>
"#,
        );
    }

    // ---- Tab 2: Quotas ----
    if can_manage_quotas {
        out.push_str(
            r#"  <div tabindex="0" id="tab-quotas-mount">
    <h2 class="screenreader-only">Account Quotas</h2>
    <div id="quotas_tab_content_mount_point"></div>
  </div>
"#,
        );
    }

    // ---- Tab 3: Integrations ----
    if can_manage_settings && ms_sync_ff {
        out.push_str("  <div tabindex=\"0\" id=\"tab-integrations-mount\">\n  </div>\n");
    }

    // ---- Tab 4: Notifications ----
    if can_manage_settings && primary_settings_root && !site_admin {
        let custom_name = ystr(yget(acct_settings, "outgoing_email_default_name"));
        let notif_vals = serde_json::to_string(&json!({
            "externalWarning": yget(acct_settings, "external_notification_warning").map(|v| ybool(Some(v), false)),
            "customName": custom_name,
            "customNameOption": if custom_name.is_none() { "default" } else { "custom" },
            "defaultName": "Instructure Canvas"
        }))
        .unwrap_or_default();
        let _ = writeln!(
            out,
            r#"    <div  tabindex="0" id="tab-notifications-mount" data-values="{}"></div>"#,
            html_esc(&notif_vals)
        );
    }

    // ---- Tab 5: Admins ----
    out.push_str("  <div tabindex=\"0\" id=\"tab-users-mount\">\n    <h2>Account Admins</h2>\n    <ul class=\"admins_list user_list list admins\">\n");
    // accounts/_account_user partial, rendered for each admin and then blank
    let account_user_li = |out: &mut String, au: Option<&edb::AccountSettingsAdminRow>, removable: bool| {
        let (li_id, style, uid, uname, rtype, email, au_id) = match au {
            Some(au) => (
                au.id.to_string(),
                "",
                au.user_id.to_string(),
                html_esc(au.user_name.as_deref().unwrap_or("")),
                html_esc(if au.role_name == "AccountAdmin" { "Account Admin" } else { au.role_name.as_str() }),
                html_esc(au.email.as_deref().unwrap_or("")),
                au.id.to_string(),
            ),
            None => (
                "blank".to_string(),
                // `' style="display: none;"'` goes through ERB escaping in Rails
                " style=&quot;display: none;&quot;",
                "%7B%7B%20user_id%20%7D%7D".to_string(),
                String::new(),
                String::new(),
                String::new(),
                "%7B%7B%20id%20%7D%7D".to_string(),
            ),
        };
        let base = html_esc(&base_url);
        let _ = write!(
            out,
            "\n<li class=\"user\" id=\"enrollment_{li_id}\"{style}>\n  <a href=\"{base}/users/{uid}\" class=\"user_name name\">{uname}</a>\n  <span class=\"membership_type\">{rtype}</span>\n  <span class=\"email\">{email}</span>\n"
        );
        if removable {
            let _ = write!(
                out,
                "    <button data-href=\"{base}/accounts/{account_id}/account_users/{au_id}\" class=\"remove_account_user_link\">\n      <i aria-hidden=\"true\" class=\"icon-end standalone-icon\"></i>\n      <span class=\"screenreader-only\">\n        Remove {uname} as an admin\n      </span>\n    </button>\n"
            );
        }
        out.push_str("</li>\n");
    };
    out.push_str("      ");
    for au in &admin_rows {
        account_user_li(&mut out, Some(au), can_manage_memberships);
    }
    if !available_roles_for_add.is_empty() {
        out.push_str("\n        ");
        account_user_li(&mut out, None, true);
    }
    out.push('\n');
    out.push_str("    </ul>\n");
    if !available_roles_for_add.is_empty() {
        let _ = write!(
            out,
            r#"    <button type="button" class="add_users_link Button Button--primary"><i class="icon-plus"></i> Account Admins</button>
    <form id="enroll_users_form" style="display: none;" action="{base_url}/accounts/{account_param}/account_users" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{csrf_input}
      <h2>Add Account Admins</h2>
      <div style="margin-top: 5px;">
        <div>
          <label for="role_id">Add More</label>
          <select name="role_id" id="admin_role_id">
"#,
            base_url = html_esc(&base_url),
        );
        for r in &available_roles_for_add {
            let _ = writeln!(
                out,
                r#"            <option value="{}">{}</option>"#,
                r.id,
                html_esc(&role_label(r))
            );
        }
        let _ = write!(
            out,
            r#"          </select>
        </div>
        <div id="user_list_boxes">
          <a id="user_lists_path" style="display:none;" href="/accounts/{account_param}/user_lists.json"></a>
          <div id="user_list_textarea_container" style="z-index: 2;">
            <input type="hidden" name="enrollment_type" value="StudentEnrollment" />
            <label for="user_list">
        Copy and paste a list of email addresses to add users.
              <textarea name="user_list" class="user_list" id="user_list"></textarea>
              Sample format: &quot;Example Student&quot; &lt;student@example.com&gt;, &quot;Lastname, Firstname&quot; &lt;firstlast@example.com&gt;, justAnEmailAddress@example.com
            </label>
          </div>
          <div id="user_list_parsed" style="z-index: 1; display:none;">
            <div class="ui-helper-reset" id="user_lists_processed_people">
              <div id="user_list_duplicates_found" class="ui-widget"> <div class="ui-state-highlight ui-corner-all"> <p> <span style="float: left; margin-right: 0 0.3em;" class="ui-icon ui-icon-info"></span> <strong>Notice:</strong> <span class="message_content"></span> </p> </div> </div>
              <div id="user_list_no_valid_users" class="ui-widget" aria-live="polite"> <div class="ui-state-highlight ui-corner-all"> <p><span style="float: left; margin-right: 0 0.3em;" class="ui-icon ui-icon-info"></span> <strong>Sorry,</strong> it does not seem as if there were any valid email addresses or login IDs typed in, please go back and try again.</p> </div> </div>
              <div id="user_list_with_errors" class="ui-widget"> <div class="ui-state-highlight ui-corner-all"> <p> <span style="float: left; margin-right: 0 0.3em;" class="ui-icon ui-icon-alert"></span> <strong>Alert:</strong> <span class="message_content"></span> </p> </div> </div>
              <div class="person ui-helper-reset ui-state-default ui-corner-all" id="user_lists_processed_person_template" title="New user" style="display:none;" tabindex="0"> <div class="name"></div> <div class="address"></div> </div>
            </div>
          </div>
        </div>
      </div>
      <div class="form-actions">
        <button type="button" class="Button go_back_button">Go back and edit the list of users</button>
        <button type="button" class="Button cancel_button">Cancel</button>
        <button type="button" class="Button Button---primary verify_syntax_button">Continue...</button>
        <button type="submit" class="Button Button--primary add_users_button">OK Looks Good, Add These Users</button>
      </div>
    </form>
"#
        );
    }
    out.push_str("  </div>\n");

    // ---- Tab 6: Announcements ----
    out.push_str("  <div tabindex=\"0\" id=\"tab-announcements-mount\">\n    <h2>Global Announcements</h2>\n");
    if can_manage_alerts {
        // `AccountNotification.default_months_in_display_cycle`
        let sa_survey = if site_admin {
            let months = canvas_db::settings::get(pool, "account_notification_default_months_in_display_cycle")
                .await?
                .map_or(9, |v| crate::api::paginate::ruby_to_i(&v));
            site_admin_survey_field(months)
        } else {
            String::new()
        };
        let _ = write!(
            out,
            r#"      <button id="add_announcement_button" class="Button Button--primary element_toggler add_notification_toggle_focus" title="Add New Announcement" aria-label="Add New Announcement">
        <i class="icon-plus"></i> New Announcement
      </button>
      <form id="add_notification_form" class="hidden_form" role="region" action="{base_url}/accounts/{account_param}/account_notifications" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{csrf_input}

        <div class="grid-row">

          <div class="col-xs-12 col-lg-6">
            <div class="ic-Form-control">
              <label for="account_notification_subject" class="ic-Label">
                Title
              </label>
              <input class="ic-Input" id="account_notification_subject" type="text" name="account_notification[subject]" />
            </div>
          </div>

          <div class="col-xs-12 col-lg-6">
            <div class="ic-Form-control">
              <label for="account_notification_icon" class="ic-Label">
                Announcement type
              </label>
              <select
                id="account_notification_icon"
                class="ic-Input"
                name="account_notification[icon]"
              >
                <option class="information" value="information">information</option>
<option class="error" value="error">error</option>
<option class="warning" value="warning">warning</option>
<option class="question" value="question">question</option>
<option class="calendar" value="calendar">calendar</option>
              </select>
            </div>
          </div>

        </div>

        <div class="ic-Form-control">
          <label class="ic-Label">Message</label>
          <textarea id="account_notification_message" class="alert_message" name="account_notification[message]">
</textarea>
{sa_message}        </div>


{sa_survey}        <div class="ic-Form-control">
          <div class="ic-Label">
            Show to
            {roles_message}
          </div>
          <div class="grid-row">
            <div class="col-xs-12 col-lg-4">
              <i id="course-roles-label">Course roles</i>
              <div class="ic-Checkbox-group" role="group" aria-labelledby="course-roles-label">
"#,
            base_url = html_esc(&base_url),
            sa_message = if site_admin { SITE_ADMIN_MESSAGE_HINTS } else { "" },
            sa_survey = sa_survey,
            roles_message = if is_root {
                "(If none are selected, show to everyone in the entire account)"
            } else {
                "(If none are selected, show to everyone in the entire sub-account)"
            },
        );
        let role_item = |out: &mut String, id: &str, lbl: &str, sr: &str| {
            let _ = writeln!(
                out,
                r#"                  <div class="ic-Form-control ic-Form-control--checkbox">
                    <input type="checkbox" name="account_notification_roles[]" id="account_notification_role_{id}_cbx" value="{id}" class="account_notification_role_cbx" />
                    <label class="ic-Label" for="account_notification_role_{id}_cbx">
                      {lbl}
                      <span class="screenreader-only">
                        {sr}
                      </span>
                    </label>
                  </div>"#
            );
        };
        for r in &course_roles {
            let lbl = html_esc(&role_label(r));
            let sr = format!("Send this announcement to users with the course role of {lbl}");
            role_item(&mut out, &r.id.to_string(), &lbl, &sr);
        }
        if is_root {
            role_item(&mut out, "NilEnrollment", "Unenrolled users", "Send this announcement to unenrolled users");
        }
        out.push_str(
            r#"              </div>
            </div>
            <div class="col-xs-12 col-lg-4">
              <i id="account-roles-label">Account roles</i>
              <div class="ic-Checkbox-group" role="group" aria-labelledby="account-roles-label">
"#,
        );
        for r in &account_roles {
            let lbl = html_esc(&role_label(r));
            let sr = format!("Send this announcement to users with the account role of {lbl}");
            role_item(&mut out, &r.id.to_string(), &lbl, &sr);
        }
        out.push_str(
            r#"              </div>
            </div>
          </div>
        </div>

        <div class="grid-row">

          <div class="col-xs-12 col-lg-6">

            <div class="ic-Form-control">
              <label class="ic-Label" for="account_notification_start_at">
                Announcement starts at
              </label>
              <span id="announcement_starts_at_hint">Format Like YYYY-MM-DD hh:mm</span>
              <input id="account_notification_start_at" class="datetime_field" aria-describedby="announcement_starts_at_hint" data-tooltip="" title="YYYY-MM-DD hh:mm" type="text" name="account_notification[start_at]" />
            </div>
          </div>

          <div class="col-xs-12 col-lg-6">
            <div class="ic-Form-control">
              <label class="ic-Label" for="account_notification_end_at">
                Announcement ends at
              </label>
              <span id="announcement_ends_at_hint">Format Like YYYY-MM-DD hh:mm</span>
              <input id="account_notification_end_at" class="datetime_field" aria-describedby="announcement_ends_at_hint" data-tooltip="" title="YYYY-MM-DD hh:mm" type="text" name="account_notification[end_at]" />
            </div>
          </div>

        </div>

"#,
        );
        if !site_admin {
            out.push_str(
                r#"          <div class="ic-Form-control ic-Form-control--checkbox">
            <input name="account_notification[send_message]" type="hidden" value="0" autocomplete="off" /><input id="account_notification_send_message" type="checkbox" value="1" name="account_notification[send_message]" />
            <label class="ic-Label" for="account_notification_send_message">Send notification directly to users when announcement starts</label>
          </div>
"#,
            );
        }
        out.push_str(
            r#"
        <div class="ic-Form-actions">
          <button type="button" class="element_toggler Button Button--secondary add_notification_cancel_focus" aria-controls="add_notification_form">
            Cancel
          </button>
          <button type="submit" class="Button Button--primary">
            Publish announcement
          </button>
        </div>
</form>"#,
        );
    }
    let announcement_tz = crate::routes::calendar::tz::CalTz::resolve(Some(&shell.time_zone))?;
    out.push_str("    <ul class=\"announcements_list unstyled_list\">\n      ");
    out.push_str(&pagination);
    out.push('\n');
    for ann in &announcements {
        let ann_roles = ann_roles_by_id.get(&ann.id).map(Vec::as_slice).unwrap_or(&[]);
        let origin = req.base_url();
        let content = crate::user_content::Req {
            ctx: &req.ctx, origin: &origin, no_verifiers: req.params.has("no_verifiers"),
        };
        let safe_msg = crate::user_content::rewrite_html(&content, ann.message.as_deref().unwrap_or(""),
            &crate::user_content::Content {
                ctx_type: "Account", ctx_id: account_id, media_ctx: None,
                location: Some(&format!("account_notification_{}", ann.id)),
                viewer: req.ctx.login.as_ref().map(|l| l.user.id), is_public: false,
            }).await?;
        render_announcement_item(
            &mut out,
            ann,
            &safe_msg,
            ann_roles,
            account_id,
            account.name.as_deref().unwrap_or(""),
            is_root,
            site_admin,
            &csrf_input,
            can_manage_alerts,
            &course_roles,
            &account_roles,
            now,
            &announcement_tz,
        )?;
    }
    out.push_str("    </ul>\n  </div>\n");

    // ---- Remaining tabs ----
    if can_read_reports {
        out.push_str("  <div tabindex=\"0\" id=\"tab-reports-mount\" data-state=\"loading\">\n    <p>Loading...</p>\n      <!-- this will be populated by an xhr request to AccountsController::reports_tab -->\n    </div>\n");
    }
    out.push_str("  <div tabindex=\"0\" id=\"tab-tools-mount\">\n    <div id=\"external_tools\"></div>\n  </div>\n");
    if ybool(yget(root_settings, "enable_alerts"), false) && can_manage_interaction_alerts {
        out.push_str("  <div tabindex=\"0\" id=\"tab-alerts-mount\">\n    <div id=\"alerts_mount_point\"></div>\n  </div>\n");
    }
    if can_view_ff {
        out.push_str("  <div tabindex=\"0\" id=\"tab-features-mount\"></div>\n");
    }
    if csp_ff && can_manage_settings && !site_admin {
        out.push_str("  <div tabindex=\"0\" id=\"tab-security-mount\"></div>\n");
    }
    if site_admin && ctx.can("manage_internal_settings") {
        out.push_str("  <div  tabindex=\"0\" id=\"tab-internal-settings-mount\"></div>\n");
    }
    if horizon_ff {
        out.push_str("  <div tabindex=\"0\" id=\"tab-canvas-career-mount\"></div>\n");
    }
    out.push_str("</div>\n\n<div id=\"rqd_mount\"></div>\n");

    if !available_roles_for_add.is_empty() {
        js_bundles.push("user_lists");
    }
    js_bundles.push("external_apps");
    if horizon_ff {
        js_bundles.push("horizon_toggle");
    }

    if !available_roles_for_add.is_empty() {
        css_bundles.push("user_list_boxes");
    }

    let page = ctx.page(Page {
        title: Some("Account Settings".into()),
        js_bundles,
        css_bundles,
        env,
        crumbs: vec![Crumb::text("Settings")],
        active_tab: Some("settings".into()),
        instui_topnav: true,
        content: out,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
/// The new-announcement form's message hints on Site Admin.
const SITE_ADMIN_MESSAGE_HINTS: &str = r#"            <p>
              Enter &quot;{{ACCOUNT_DOMAIN}}&quot; to substitute the user&#39;s root account domain
            </p>
            <p>
              Enter &quot;{{CANVAS_USER_ID}}&quot; to substitute the user&#39;s unique Canvas ID
            </p>
"#;

/// `_edit_account_notification`'s message hints on Site Admin.
const EDIT_SITE_ADMIN_MESSAGE_HINTS: &str = r#"      <p>Enter &quot;{{ACCOUNT_DOMAIN}}&quot; to substitute the user&#39;s root account domain</p>
      <p>Enter &quot;{{CANVAS_USER_ID}}&quot; to substitute the user&#39;s unique Canvas ID</p>
"#;

/// The survey checkbox the new-announcement form shows on Site Admin.
fn site_admin_survey_field(months: i64) -> String {
    format!(
        r#"          <div class="ic-Checkbox-group">
            <div class="ic-Form-control ic-Form-control--checkbox">
              <div id="survey_announcement_field">
                <input type="checkbox" name="account_notification[required_account_service]" id="account_notification_required_account_service" value="account_survey_notifications" />
                <label class="ic-Label" for="account_notification_required_account_service">
                  Site Admin Only. Send to 1 / <input value="{months}" disabled="disabled" type="text" name="account_notification[months_in_display_cycle]" id="account_notification_months_in_display_cycle" /> users in enabled accounts each month.
                </label>
              </div>
            </div>
          </div>
"#
    )
}

fn present_time_utc(dt: chrono::NaiveDateTime) -> String {
    use chrono::Timelike;
    let (is_pm, hour12) = dt.hour12();
    let ampm = if is_pm { "pm" } else { "am" };
    if dt.minute() == 0 {
        format!("{hour12}{ampm}")
    } else {
        format!("{hour12}:{:02}{ampm}", dt.minute())
    }
}

fn datetime_string_utc(dt: chrono::NaiveDateTime, now: chrono::NaiveDateTime) -> String {
    use chrono::Datelike;
    let d = dt.date();
    let date_s = if d.year() == now.date().year() {
        dt.format("%b %-d").to_string()
    } else {
        dt.format("%b %-d, %Y").to_string()
    };
    format!("{date_s} at {}", present_time_utc(dt))
}

fn notification_icon_type(icon: Option<&str>) -> &str {
    match icon {
        Some("help") => "warning",
        Some("people" | "file" | "group") => "information",
        Some("calendar_icon") => "calendar",
        Some(s) if !s.is_empty() => s,
        _ => "warning",
    }
}

fn notification_icon_classname(icon: Option<&str>) -> &'static str {
    match notification_icon_type(icon) {
        "information" => "icon-info",
        "calendar" => "icon-calendar-month",
        "question" => "icon-question",
        _ => "icon-warning",
    }
}

fn notification_container_classname(icon: Option<&str>) -> &'static str {
    match notification_icon_type(icon) {
        "error" => "danger",
        "question" | "calendar" | "information" => "info",
        _ => "alert",
    }
}

fn accessible_message_icon_text(icon_type: &str) -> &'static str {
    match icon_type {
        "information" => "information",
        "error" => "error",
        "question" => "question",
        "calendar" => "calendar",
        "announcement" => "announcement",
        "invitation" => "invitation",
        _ => "warning",
    }
}

#[allow(clippy::too_many_arguments)]
fn render_announcement_item(
    out: &mut String,
    ann: &edb::AccountSettingsAnnouncementRow,
    safe_msg: &str,
    ann_roles: &[edb::NotificationRoleRow],
    account_id: i64,
    account_name: &str,
    is_root: bool,
    site_admin: bool,
    csrf_input: &str,
    can_manage_alerts: bool,
    course_roles: &[rdb::RoleRow],
    account_roles: &[rdb::RoleRow],
    now: chrono::NaiveDateTime,
    tz: &crate::routes::calendar::tz::CalTz,
) -> Result<(), Fallback> {
    let raw_msg = ann.message.as_deref().unwrap_or("");
    let subj = ann.subject.as_deref().unwrap_or("");
    let subj_esc = html_esc(subj);
    let icon_type = notification_icon_type(ann.icon.as_deref());
    let container_cls = notification_container_classname(ann.icon.as_deref());
    let icon_cls = notification_icon_classname(ann.icon.as_deref());
    let sr_icon = accessible_message_icon_text(icon_type);
    let aid = ann.id;
    let roles_msg = if is_root {
        "(If none are selected, show to everyone in the entire account)"
    } else {
        "(If none are selected, show to everyone in the entire sub-account)"
    };

    let _ = write!(
        out,
        r#"        <li class="announcements_list_item">
          <div class="ic-notification ic-notification--admin-created ic-notification--{container_cls}">
            <div class="ic-notification__icon" role="presentation">
              <i class="{icon_cls}"></i>
              <span class="screenreader-only">
                {sr_icon}
              </span>
            </div>
            <div class="notification_account_content">
              <div class="ic-notification__content">
                <div class="ic-notification__message">
                  <h2 class="ic-notification__title notification_subject">
                    {subj_esc}
                  </h2>
                  <span class="notification_message">
                    {safe_msg}
                  </span>
"#,
    );
    if can_manage_alerts {
        // `context_url(@account, ...)`: `Account#to_param`
        let account_param = if site_admin { "site_admin".to_string() } else { account_id.to_string() };
        let del_url = html_esc(&format!("/accounts/{account_param}/account_notifications/{aid}"));
        let _ = write!(
            out,
            r#"                    <div class="ic-notification__admin-actions">
                      <button
                        type="button"
                        id="notification_copy_{aid}"
                        title="Copy announcement {subj_esc}"
                        class="Button Button--icon-action element_toggler copy_notification_toggle_focus"
                        data-copy-toggle-id="{aid}"
                      >
                        <span class="screenreader-only">Copy announcement {subj_esc}</span>
                        <i class="icon-copy"></i>
                      </button>
                      <button
                        type="button"
                        id="notification_edit_{aid}"
                        title="Edit announcement {subj_esc}"
                        class="Button Button--icon-action element_toggler edit_notification_toggle_focus"
                        aria-controls="edit_notification_form_{aid}"
                        data-edit-toggle-id="{aid}"
                      >
                        <span class="screenreader-only">Edit announcement {subj_esc}</span>
                        <i class="icon-edit"></i>
                      </button>
                      <button
                        type="button"
                        data-url="{del_url}"
                        class="Button Button--icon-action delete_notification_link"
                        title="Delete announcement {subj_esc}"
                      >
                        <span class="screenreader-only">Delete announcement {subj_esc}</span>
                        <i class="icon-trash"></i>
                      </button>
                    </div>
"#,
        );
    }
    // `datetime_string` / `iso8601` in `Time.zone`
    let (start_l, end_l, now_l) = (tz.utc_to_local(ann.start_at), tz.utc_to_local(ann.end_at), tz.utc_to_local(now));
    let start_s = datetime_string_utc(start_l, now_l);
    let end_s = datetime_string_utc(end_l, now_l);
    let author_html = if let Some(uid) = ann.user_id {
        let base_name = ann
            .author_short_name
            .as_deref()
            .or(ann.author_name.as_deref())
            .unwrap_or("");
        let display = match ann.author_pronouns.as_deref().filter(|p| !p.is_empty()) {
            Some(p) => format!("{base_name} ({p})"),
            None => base_name.to_string(),
        };
        format!(r#"<a href="/users/{uid}">{}</a>"#, html_esc(&display))
    } else {
        String::new()
    };
    let _ = write!(
        out,
        r#"                </div>
              </div>
              <span class="notification_account_content_text">
                  This is an announcement from <b>{from_name}</b>
              </span>
            </div>

          </div>
          <div class="announcement-details">
            <div class="announcement-details-post-info">
              <div class="announcement-details-post-info__datetime">
                from {start_s} to {end_s}
              </div>
              <div class="announcement-details-post-info__sender">
                {author_html}
              </div>
            </div>
"#,
        from_name = if site_admin { "Canvas Administration".to_string() } else { html_esc(account_name) },
    );
    if let Some(ref svc) = ann.required_account_service {
        let svc_name = match svc.as_str() {
            "account_survey_notifications" => "Account Surveys",
            _ => "",
        };
        let _ = writeln!(out, "              <div>\n                {svc_name}\n              </div>");
    }
    if !ann_roles.is_empty() {
        let _ = write!(
            out,
            "              <div class=\"announcement-details-roles\">\n                Send only to the following types of users:\n                {roles_msg}\n                <ul>\n"
        );
        for r in ann_roles {
            for rt in course_roles.iter().filter(|rt| Some(rt.id) == r.role_id) {
                let _ = writeln!(out, "                      <li>{}</li>", html_esc(&role_label(rt)));
            }
            if r.role_id.is_none() {
                out.push_str("                      <li>Unenrolled users</li>\n");
            }
            for rt in account_roles.iter().filter(|rt| Some(rt.id) == r.role_id) {
                let _ = writeln!(out, "                      <li>{}</li>", html_esc(&role_label(rt)));
            }
        }
        out.push_str("                </ul>\n              </div>\n");
    }
    if let Some(m) = ann.months_in_display_cycle {
        let _ = writeln!(
            out,
            "              <div>\n                Sent to 1 / {m} users each month\n              </div>"
        );
    }

    if can_manage_alerts {
        let role_ids: Vec<Option<i64>> = ann_roles.iter().map(|r| r.role_id).collect();
        let cur_icon = ann.icon.as_deref().unwrap_or("");
        let _ = write!(
            out,
            r#"<form id="edit_notification_form_{aid}" class="edit_notification_form hidden_form" role="region" action="/accounts/{account_id}/account_notifications/{aid}" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" /><input type="hidden" name="_method" value="put" autocomplete="off" />{csrf_input}

  <div class="grid-row">

    <div class="col-xs-12 col-lg-6">
      <div class="ic-Form-control">
        <label for="account_notification_subject_{aid}" class="ic-Label">
          Title
        </label>
        <input value="{subj_esc}" class="ic-Input" id="account_notification_subject_{aid}" type="text" name="account_notification[subject]" />
      </div>
    </div>

    <div class="col-xs-12 col-lg-6">
      <div class="ic-Form-control">
        <label for="account_notification_icon_{aid}" class="ic-Label">
          Announcement type
        </label>
        <select id="account_notification_icon_{aid}" class="ic-Input" name="account_notification[icon]">
"#,
        );
        for &(val, lbl) in &[
            ("information", "information"),
            ("error", "error"),
            ("warning", "warning"),
            ("question", "question"),
            ("calendar", "calendar"),
        ] {
            let sel = if cur_icon == val { r#" selected="selected""# } else { "" };
            let _ = writeln!(out, r#"<option class="{val}"{sel} value="{val}">{lbl}</option>"#);
        }
        let _ = write!(
            out,
            r#"        </select>
      </div>
    </div>

  </div>

  <div class="ic-Form-control">
    <label for="account_notification_message_{aid}" class="ic-Label">
      Message
    </label>
    <textarea id="account_notification_message_{aid}" class="alert_message edit_notification_form" name="account_notification[message]">
{msg_esc}</textarea>
{sa_hints}  </div>

  <div class="ic-Form-control">
    <div class="ic-Label">
      Show to
      {roles_msg}
    </div>
    <div class="grid-row">
      <div class="col-xs-12 col-lg-4">
        <i id="course-roles-label">Course roles</i>
        <div class="ic-Checkbox-group" role="group" aria-labelledby="course-roles-label">
"#,
            msg_esc = html_esc(raw_msg),
            sa_hints = if site_admin { EDIT_SITE_ADMIN_MESSAGE_HINTS } else { "" },
        );
        let edit_role_cbx = |out: &mut String, rid_str: &str, checked: bool, lbl: &str, sr: &str| {
            let chk = if checked { r#" checked="checked""# } else { "" };
            let _ = writeln!(
                out,
                r#"            <div class="ic-Form-control ic-Form-control--checkbox">
              <input type="checkbox" name="account_notification_roles[]" id="account_notification_role_{rid_str}_cbx_{aid}" value="{rid_str}" class="account_notification_role_cbx"{chk} />
              <label class="ic-Label" for="account_notification_role_{rid_str}_cbx_{aid}">
                {lbl}
                <span class="screenreader-only">
                  {sr}
                </span>
              </label>
            </div>"#
            );
        };
        for r in course_roles {
            let lbl = html_esc(&role_label(r));
            let sr = format!("Send this announcement to users with the course role of {lbl}");
            edit_role_cbx(out, &r.id.to_string(), role_ids.contains(&Some(r.id)), &lbl, &sr);
        }
        if is_root {
            edit_role_cbx(
                out,
                "NilEnrollment",
                role_ids.contains(&None),
                "Unenrolled users",
                "Send this announcement to unenrolled users",
            );
        }
        out.push_str(
            r#"        </div>
      </div>
      <div class="col-xs-12 col-lg-4">
        <i id="account-roles-label">Account roles</i>
        <div class="ic-Checkbox-group" role="group" aria-labelledby="account-roles-label">
"#,
        );
        for r in account_roles {
            let lbl = html_esc(&role_label(r));
            let sr = format!("Send this announcement to users with the account role of {lbl}");
            edit_role_cbx(out, &r.id.to_string(), role_ids.contains(&Some(r.id)), &lbl, &sr);
        }
        let start_iso = iso8601_in(tz, ann.start_at);
        let end_iso = iso8601_in(tz, ann.end_at);
        let start_past = start_l.date() < now_l.date();
        let end_past = end_l.date() < now_l.date();
        let start_input = if start_past {
            format!(
                r#"<input value="{start_s}" id="account_notification_start_at_{aid}" class="datetime_field" aria-describedby="announcement_starts_at_hint" data-initial-value="{start_iso}" title="YYYY-MM-DD hh:mm" readonly="readonly" type="text" name="account_notification[start_at]" />"#
            )
        } else {
            format!(
                r#"<input value="{start_s}" id="account_notification_start_at_{aid}" class="datetime_field" aria-describedby="announcement_starts_at_hint" data-initial-value="{start_iso}" data-tooltip="" title="YYYY-MM-DD hh:mm" type="text" name="account_notification[start_at]" />"#
            )
        };
        let end_input = if end_past {
            format!(
                r#"<input value="{end_s}" id="account_notification_end_at_{aid}" class="datetime_field" aria-describedby="announcement_ends_at_hint" data-initial-value="{end_iso}" title="YYYY-MM-DD hh:mm" readonly="readonly" type="text" name="account_notification[end_at]" />"#
            )
        } else {
            format!(
                r#"<input value="{end_s}" id="account_notification_end_at_{aid}" class="datetime_field" aria-describedby="announcement_ends_at_hint" data-initial-value="{end_iso}" data-tooltip="" title="YYYY-MM-DD hh:mm" type="text" name="account_notification[end_at]" />"#
            )
        };
        let send_checked = ann.send_message && ann.messages_sent_at.is_none();
        let send_chk_attr = if send_checked { r#" checked="checked""# } else { "" };
        let send_label = if ann.messages_sent_at.is_some() {
            "Re-send notification directly to users when announcement starts"
        } else {
            "Send notification directly to users when announcement starts"
        };
        let send_block = if site_admin {
            String::new()
        } else {
            format!(
                r#"    <div class="ic-Form-control ic-Form-control--checkbox">
      <input name="account_notification[send_message]" type="hidden" value="0" autocomplete="off" /><input id="account_notification_send_message_{aid}" type="checkbox" value="1"{send_chk_attr} name="account_notification[send_message]" />
      <label class="ic-Label" for="account_notification_send_message_{aid}">{send_label}</label>
    </div>
"#
            )
        };
        let _ = write!(
            out,
            r#"        </div>
      </div>
    </div>
  </div>

  <div class="grid-row">
    <div class="col-xs-12 col-lg-6">
      <div class="ic-Form-control">
        <label class="ic-Label" for="account_notification_start_at_{aid}">
          Announcement starts at
        </label>
        <span id="announcement_starts_at_hint">Format Like YYYY-MM-DD hh:mm</span>
        {start_input}
      </div>
    </div>
    <div class="col-xs-12 col-lg-6">
      <div class="ic-Form-control">
        <label class="ic-Label" for="account_notification_end_at_{aid}">
          Announcement ends at
        </label>
        <span id="announcement_ends_at_hint">Format Like YYYY-MM-DD hh:mm</span>
        {end_input}
      </div>
    </div>
  </div>

{send_block}
  <div class="ic-Form-actions">
    <button name="button" type="submit" class="element_toggler btn button-secondary edit_cancel_focus" aria-controls="edit_notification_form_{aid}" data-cancel-focus-id="{aid}">Cancel</button>
    <button name="button" type="submit" class="btn btn-primary">Save Changes</button>
  </div>
</form>
"#,
        );
    }

    out.push_str("          </div>\n        </li>\n");
    Ok(())
}

/// `TimeWithZone#iso8601`: `Z` in UTC, else the offset.
fn iso8601_in(tz: &crate::routes::calendar::tz::CalTz, utc: chrono::NaiveDateTime) -> String {
    let local = tz.utc_to_local(utc).format("%Y-%m-%dT%H:%M:%S");
    let off = tz.offset_at_utc(utc);
    if off == 0 && tz.is_utc() {
        return format!("{local}Z");
    }
    let sign = if off < 0 { '-' } else { '+' };
    let a = off.abs();
    format!("{local}{sign}{:02}:{:02}", a / 3600, (a % 3600) / 60)
}
