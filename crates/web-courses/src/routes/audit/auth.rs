//! `AuthenticationAuditApiController`:
//! - `GET /api/v1/audit/authentication/users/{user_id}` (`for_user`)
//! - `GET /api/v1/audit/authentication/accounts/{account_id}` (`for_account`)
//! - `GET /api/v1/audit/authentication/logins/{login_id}` (`for_login`)

use std::collections::{BTreeSet, HashMap, HashSet};

use canvas_db::audit_rows::{self, AuthEventRow, AuthFilter, BookmarkCursor};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::{Need, Rows, ProjectionError, time};
use serde_json::{Value, json};

use super::bookmark::{self, MergedPage, SimplePage, parse_query_time};
use super::linked::{
    ApiId, apply_test_mode_utc_default, check_request_env, parse_api_id,
    page_view_json, pseudonym_json,
};
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::courses::{self, Outcome, Perm, require_user, unauthorized, view};

const DEFAULT_DB_FINGERPRINT: &str = "public";

pub async fn for_login(call: Call, raw_login_id: String, lang: Option<String>) -> Outcome {
    check_request_env(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    // `Pseudonym.active.find(params[:login_id])` casts as `where` does (the
    // Rails probe: `2abc` and ` 2` find pseudonym 2)
    let Some(id) = crate::api::find::where_id(&raw_login_id) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(pseudonym) = audit_rows::find_active_pseudonym(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let scope = GroupScope {
        users: me.into_iter().collect(),
        accounts: vec![AccountId(pseudonym.account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| account_visible(p, pseudonym.account_id, me) || account_visible(p, p.facts.site_admin.0, me))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let oldest = parse_query_time(&call.ctx, &call.params, "start_time").await?;
    let newest = parse_query_time(&call.ctx, &call.params, "end_time").await?;
    let zone = bookmark::Zone::of(&call.ctx).await?;
    let page = match SimplePage::from_params(&call.params, &zone)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };
    let mut rows = audit_rows::auth_events(
        pool,
        AuthFilter::Pseudonym(pseudonym.id),
        oldest,
        newest,
        page.cursor,
        page.per_page + 1,
    )
    .await?;
    let has_more = rows.len() as i64 > page.per_page;
    rows.truncate(page.per_page as usize);
    let next_page = if has_more {
        rows.last().map(|r| SimplePage::next_page(&zone, r.created_at, r.id))
    } else {
        None
    };

    let path = format!("/api/v1/audit/authentication/logins/{}", pseudonym.id);
    let link = bookmark::link_header(
        &call.origin,
        &path,
        &call.params,
        page.per_page,
        &page.current_page,
        next_page.as_deref(),
    );
    render_compound(&call, &rows, &link).await
}

pub async fn for_account(call: Call, raw_account_id: String, lang: Option<String>) -> Outcome {
    check_request_env(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(account_id) = find_account(&call, &raw_account_id, true, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let scope = GroupScope {
        users: me.into_iter().collect(),
        accounts: vec![AccountId(account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| account_visible(p, account_id, me) || account_visible(p, p.facts.site_admin.0, me))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let oldest = parse_query_time(&call.ctx, &call.params, "start_time").await?;
    let newest = parse_query_time(&call.ctx, &call.params, "end_time").await?;
    let zone = bookmark::Zone::of(&call.ctx).await?;
    let page = match SimplePage::from_params(&call.params, &zone)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };
    let mut rows = audit_rows::auth_events(
        pool,
        AuthFilter::Account(account_id),
        oldest,
        newest,
        page.cursor,
        page.per_page + 1,
    )
    .await?;
    let has_more = rows.len() as i64 > page.per_page;
    rows.truncate(page.per_page as usize);
    let next_page = if has_more {
        rows.last().map(|r| SimplePage::next_page(&zone, r.created_at, r.id))
    } else {
        None
    };

    let path = format!("/api/v1/audit/authentication/accounts/{account_id}");
    let link = bookmark::link_header(
        &call.origin,
        &path,
        &call.params,
        page.per_page,
        &page.current_page,
        next_page.as_deref(),
    );
    render_compound(&call, &rows, &link).await
}

pub async fn for_user(call: Call, raw_user_id: String, lang: Option<String>) -> Outcome {
    check_request_env(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(user_id) = find_active_user(&call, &raw_user_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let me = me_id.map(UserId);
    let user_accounts = audit_rows::user_pseudonym_account_ids(pool, user_id).await?;
    let scope = GroupScope {
        users: me.into_iter().collect(),
        accounts: user_accounts.iter().copied().map(AccountId).collect(),
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (full_access, visible_accounts) = perm
        .ask(|p| {
            let is_self_or_sa =
                me_id == Some(user_id) || account_visible(p, p.facts.site_admin.0, me);
            if is_self_or_sa {
                return (true, vec![]);
            }
            let vis: Vec<i64> = user_accounts
                .iter()
                .copied()
                .filter(|&a| account_visible(p, a, me))
                .collect();
            let all_vis = !user_accounts.is_empty() && vis.len() == user_accounts.len();
            (all_vis, vis)
        })
        .await?;

    if !full_access && visible_accounts.is_empty() {
        return Ok(unauthorized(&call));
    }

    let oldest = parse_query_time(&call.ctx, &call.params, "start_time").await?;
    let newest = parse_query_time(&call.ctx, &call.params, "end_time").await?;
    let zone = bookmark::Zone::of(&call.ctx).await?;
    let page = match MergedPage::from_params(&call.params, &zone)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };

    // Both `Auditors::Authentication.for_user` and `.for_pseudonyms` return a
    // `BookmarkedCollection.merge(...)`.
    let sources: Vec<(Value, AuthFilter)> = if full_access {
        vec![(Value::String(DEFAULT_DB_FINGERPRINT.to_string()), AuthFilter::User(user_id))]
    } else {
        let p_ids = audit_rows::user_active_pseudonym_ids_in_accounts(pool, user_id, &visible_accounts).await?;
        // Labelled by `pseudonym.global_id`.
        let base = crate::session_sync::global_base(pool).await?;
        p_ids.into_iter().map(|pid| (Value::from(base + pid), AuthFilter::Pseudonym(pid))).collect()
    };

    let start_index = page
        .label
        .as_ref()
        .and_then(|lbl| sources.iter().position(|(l, _)| l == lbl));

    let mut buckets: Vec<(Value, Vec<AuthEventRow>, bool)> = Vec::with_capacity(sources.len());
    for (idx, (label, filter)) in sources.into_iter().enumerate() {
        let include_bm = start_index.is_some_and(|si| idx > si);
        let cursor = page.leaf.map(|c| match c {
            BookmarkCursor::TimeAndId { created_at, id, .. } => {
                BookmarkCursor::TimeAndId { created_at, id, include: include_bm }
            }
            BookmarkCursor::TimeOnly { created_at } => BookmarkCursor::TimeOnly { created_at },
        });
        let mut rows = audit_rows::auth_events(pool, filter, oldest, newest, cursor, page.per_page + 1).await?;
        let has_more = rows.len() as i64 > page.per_page;
        rows.truncate(page.per_page as usize);
        buckets.push((label, rows, has_more));
    }

    // `MergeProxy#execute_pager`: pick the bucket whose front item has the
    // smallest `([created_at.to_s, id], index)`.
    let mut positions = vec![0usize; buckets.len()];
    let mut merged: Vec<(Value, AuthEventRow)> = Vec::with_capacity(page.per_page as usize);
    while (merged.len() as i64) < page.per_page {
        let best = (0..buckets.len())
            .filter(|&i| positions[i] < buckets[i].1.len())
            .min_by(|&a, &b| {
                let ra = &buckets[a].1[positions[a]];
                let rb = &buckets[b].1[positions[b]];
                (zone.to_s(ra.created_at), ra.id, a)
                    .cmp(&(zone.to_s(rb.created_at), rb.id, b))
            });
        let Some(idx) = best else { break };
        let item = buckets[idx].1[positions[idx]].clone();
        positions[idx] += 1;
        merged.push((buckets[idx].0.clone(), item));
    }
    let has_more = buckets
        .iter()
        .enumerate()
        .any(|(i, (_, rows, sub_more))| positions[i] < rows.len() || *sub_more);
    let next_page = if has_more {
        merged
            .last()
            .map(|(lbl, r)| MergedPage::next_page(&zone, lbl.clone(), r.created_at, r.id))
    } else {
        None
    };

    let events: Vec<AuthEventRow> = merged.into_iter().map(|(_, r)| r).collect();
    let path = format!("/api/v1/audit/authentication/users/{user_id}");
    let link = bookmark::link_header(
        &call.origin,
        &path,
        &call.params,
        page.per_page,
        &page.current_page,
        next_page.as_deref(),
    );
    render_compound(&call, &events, &link).await
}

fn account_visible(p: &canvas_policy::Policy<'_>, account_id: i64, me: Option<UserId>) -> bool {
    let a = p.account(AccountId(account_id));
    p.grants(a, me, "view_statistics") || p.grants(a, me, "manage_user_logins")
}

pub async fn find_account(
    call: &Call,
    raw: &str,
    root_only: bool,
    active_only: bool,
) -> Result<Option<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let id = match raw {
        "self" => Some(call.ctx.domain_root_account.id),
        "default" => Some(crate::site_admin::default_id(&call.ctx).await?),
        "site_admin" => Some(crate::site_admin::id(&call.ctx).await?),
        _ => None,
    };
    if let Some(id) = id {
        return Ok(audit_rows::find_account_by_id(pool, id, root_only, active_only).await?);
    }
    match parse_api_id(raw)? {
        ApiId::Numeric(n) => {
            Ok(audit_rows::find_account_by_id(pool, n, root_only, active_only).await?)
        }
        ApiId::Uuid(u) => {
            Ok(audit_rows::find_account_by_sis(pool, "uuid", &u, None, root_only, active_only).await?)
        }
        ApiId::Sis { kind, value } => {
            let (col, scoped) = match kind.as_str() {
                "sis_account_id" => ("sis_source_id", true),
                "sis_integration_id" => ("integration_id", true),
                "lti_context_id" => ("lti_context_id", false),
                _ => return Ok(None),
            };
            let root = scoped.then_some(call.ctx.domain_root_account.id);
            Ok(audit_rows::find_account_by_sis(pool, col, &value, root, root_only, active_only).await?)
        }
        ApiId::Invalid => Ok(None),
    }
}

/// `api_find(User.active, raw)`.
pub async fn find_active_user(call: &Call, raw: &str) -> Result<Option<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    match crate::api::find::user_id(pool, call.ctx.domain_root_account.id, me, raw).await? {
        Some(id) => Ok(audit_rows::find_active_user_by_id(pool, id).await?),
        None => Ok(None),
    }
}

async fn render_compound(call: &Call, events: &[AuthEventRow], link: &str) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let pv4 = audit_rows::page_views_pv4(pool).await?;

    let pseudonym_ids: Vec<i64> = events
        .iter()
        .map(|e| e.pseudonym_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let pseudonyms = audit_rows::pseudonyms_by_ids(pool, &pseudonym_ids).await?;
    let account_ids: Vec<i64> = pseudonyms
        .iter()
        .map(|p| p.account_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let existing_accounts = audit_rows::existing_account_ids(pool, &account_ids).await?;

    let user_ids: Vec<i64> = events
        .iter()
        .map(|e| e.user_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let existing_users = audit_rows::existing_user_ids(pool, &user_ids).await?;

    let req_ids: Vec<String> = events
        .iter()
        .map(|e| e.request_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let page_views = if pv4 {
        vec![]
    } else {
        audit_rows::page_views_by_request_ids(pool, &req_ids).await?
    };
    let pv_set: HashSet<&str> = page_views.iter().map(|pv| pv.request_id.as_str()).collect();

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let need = Need {
        users: existing_users.clone(),
        account_json: existing_accounts.clone(),
        viewer: me,
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    apply_test_mode_utc_default(&mut rows, call.ctx.app.test_mode);

    let mut scope = rows.policy_scope(me, call.ctx.domain_root_account.id);
    scope.accounts.extend(pseudonyms.iter().map(|p| AccountId(p.account_id)));
    let mut perm = Perm::load(call, &scope).await?;

    let (logins_json, accounts_json, users_json) = perm
        .ask(|p| -> Result<(Vec<Value>, Vec<Value>, Vec<Value>), ProjectionError> {
            let v = view(call, p, &rows);
            let mut sis_rights: HashMap<i64, bool> = HashMap::new();
            let logins: Vec<Value> = pseudonyms
                .iter()
                .map(|ps| {
                    let can_sis = *sis_rights.entry(ps.account_id).or_insert_with(|| {
                        let a = p.account(AccountId(ps.account_id));
                        p.grants(a, me.map(UserId), "read_sis")
                            || p.grants(a, me.map(UserId), "manage_sis")
                    });
                    pseudonym_json(ps, can_sis)
                })
                .collect();
            let accounts: Vec<Value> = existing_accounts
                .iter()
                .map(|&id| v.account_json(id, &[], false).map(Value::Object))
                .collect::<Result<Vec<_>, _>>()?;
            let users: Vec<Value> = existing_users
                .iter()
                .map(|&id| {
                    v.user_json_in_account(id, call.ctx.domain_root_account.id, &[], &[])
                        .map(Value::Object)
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok((logins, accounts, users))
        })
        .await??;

    let page_views_json: Vec<Value> = page_views.iter().map(page_view_json).collect();

    let events_json: Vec<Value> = events
        .iter()
        .map(|e| {
            let pv = pv_set.contains(e.request_id.as_str()).then_some(e.request_id.as_str());
            json!({
                "id": e.uuid,
                "created_at": time(Some(e.created_at)),
                "event_type": e.event_type,
                "links": {
                    "login": e.pseudonym_id,
                    "account": e.account_id,
                    "user": e.user_id,
                    "page_view": pv,
                }
            })
        })
        .collect();

    let body = json!({
        "links": {
            "events.login": null,
            "events.account": format!("{}/api/v1/accounts/{{events.account}}", call.origin),
            "events.user": null,
            "events.page_view": null,
        },
        "events": events_json,
        "linked": {
            "logins": logins_json,
            "accounts": accounts_json,
            "users": users_json,
            "page_views": page_views_json,
        }
    });
    let _ = courses::accept_language;
    Ok(api::with_link(call.json(body), link))
}
