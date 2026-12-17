//! `OutcomeGroupsApiController` (`app/controllers/outcome_groups_api_controller.rb`).
//! Handles all course, account, and global outcome_groups routes:
//! `redirect`, `index`, `link_index`, `show`, `update`, `destroy`, `outcomes`,
//! `link` (POST/PUT), `unlink`, `subgroups`, `create`, `import`.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::outcomes_rubrics_rows::{
    self as db, ContentTagRow, LearningOutcomeGroupRow, LearningOutcomeRow,
};
use canvas_db::outcomes_rubrics_writes::{self as writes, NewOutcome};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use super::common::{
    ContextObj, MasteryScaleOpts, Outcome, OutcomeCriterion, OutcomeJsonOpts, Perm, ScopeKind,
    can_edit_outcome, load_context, outcome_group_json, outcome_link_json, parse_id,
    resolved_outcome_calculation_method, resolved_outcome_proficiency, scope_for_context,
    unauthorized,
};
use super::outcomes_api::{
    CALCULATION_METHODS, default_calculation_int, parse_ratings_param, ruby_to_f,
    valid_calculation_int,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

// ---- Route entrypoints ----

pub async fn course_redirect(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| redirect(call, ScopeKind::Course, Some(cid))).await
}
pub async fn account_redirect(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| redirect(call, ScopeKind::Account, Some(aid))).await
}
pub async fn global_redirect(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, move |call| redirect(call, ScopeKind::Global, None)).await
}

pub async fn course_index(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| index(call, ScopeKind::Course, Some(cid))).await
}
pub async fn account_index(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| index(call, ScopeKind::Account, Some(aid))).await
}

pub async fn course_link_index(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    serve_links(app, req, ScopeKind::Course, cid).await
}
pub async fn account_link_index(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    serve_links(app, req, ScopeKind::Account, aid).await
}

pub async fn course_show(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| show(call, ScopeKind::Course, Some(cid), id)).await
}
pub async fn account_show(State(app): State<AppState>, Path((aid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| show(call, ScopeKind::Account, Some(aid), id)).await
}
pub async fn global_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| show(call, ScopeKind::Global, None, id)).await
}

pub async fn course_update(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update(call, ScopeKind::Course, Some(cid), id)).await
}
pub async fn account_update(State(app): State<AppState>, Path((aid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update(call, ScopeKind::Account, Some(aid), id)).await
}
pub async fn global_update(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update(call, ScopeKind::Global, None, id)).await
}

pub async fn course_destroy(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| destroy(call, ScopeKind::Course, Some(cid), id)).await
}
pub async fn account_destroy(State(app): State<AppState>, Path((aid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| destroy(call, ScopeKind::Account, Some(aid), id)).await
}
pub async fn global_destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| destroy(call, ScopeKind::Global, None, id)).await
}

pub async fn course_outcomes(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| outcomes(call, ScopeKind::Course, Some(cid), id)).await
}
pub async fn account_outcomes(State(app): State<AppState>, Path((aid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| outcomes(call, ScopeKind::Account, Some(aid), id)).await
}
pub async fn global_outcomes(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| outcomes(call, ScopeKind::Global, None, id)).await
}

pub async fn course_link_create(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| link(call, ScopeKind::Course, Some(cid), id, None)).await
}
pub async fn account_link_create(State(app): State<AppState>, Path((aid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| link(call, ScopeKind::Account, Some(aid), id, None)).await
}
pub async fn global_link_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| link(call, ScopeKind::Global, None, id, None)).await
}

pub async fn course_link_existing(
    State(app): State<AppState>,
    Path((cid, id, oid)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| link(call, ScopeKind::Course, Some(cid), id, Some(oid))).await
}
pub async fn account_link_existing(
    State(app): State<AppState>,
    Path((aid, id, oid)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| link(call, ScopeKind::Account, Some(aid), id, Some(oid))).await
}
pub async fn global_link_existing(
    State(app): State<AppState>,
    Path((id, oid)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| link(call, ScopeKind::Global, None, id, Some(oid))).await
}

pub async fn course_unlink(
    State(app): State<AppState>,
    Path((cid, id, oid)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| unlink(call, ScopeKind::Course, Some(cid), id, oid)).await
}
pub async fn account_unlink(
    State(app): State<AppState>,
    Path((aid, id, oid)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| unlink(call, ScopeKind::Account, Some(aid), id, oid)).await
}
pub async fn global_unlink(
    State(app): State<AppState>,
    Path((id, oid)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| unlink(call, ScopeKind::Global, None, id, oid)).await
}

pub async fn course_subgroups(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| subgroups(call, ScopeKind::Course, Some(cid), id)).await
}
pub async fn account_subgroups(State(app): State<AppState>, Path((aid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| subgroups(call, ScopeKind::Account, Some(aid), id)).await
}
pub async fn global_subgroups(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| subgroups(call, ScopeKind::Global, None, id)).await
}

pub async fn course_create(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create(call, ScopeKind::Course, Some(cid), id)).await
}
pub async fn account_create(State(app): State<AppState>, Path((aid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create(call, ScopeKind::Account, Some(aid), id)).await
}
pub async fn global_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create(call, ScopeKind::Global, None, id)).await
}

pub async fn course_import(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| import_group(call, ScopeKind::Course, Some(cid), id)).await
}
pub async fn account_import(State(app): State<AppState>, Path((aid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| import_group(call, ScopeKind::Account, Some(aid), id)).await
}
pub async fn global_import(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| import_group(call, ScopeKind::Global, None, id)).await
}

// ---- Auth & helpers ----

async fn can_read_outcomes(perm: &mut Perm<'_>, ctx: &ContextObj, me: Option<UserId>) -> Result<bool, Fallback> {
    let right = match ctx {
        ContextObj::Global => "read_global_outcomes",
        _ => "read_outcomes",
    };
    perm.context_grants(ctx, me, right).await
}

async fn can_manage_outcomes(perm: &mut Perm<'_>, ctx: &ContextObj, me: Option<UserId>) -> Result<bool, Fallback> {
    let right = match ctx {
        ContextObj::Global => "manage_global_outcomes",
        _ => "manage_outcomes",
    };
    perm.context_grants(ctx, me, right).await
}

async fn load_parent_map(
    pool: &canvas_db::PgPool,
    groups: &[LearningOutcomeGroupRow],
) -> Result<HashMap<i64, LearningOutcomeGroupRow>, Fallback> {
    let parent_ids: Vec<i64> = groups
        .iter()
        .filter_map(|g| g.learning_outcome_group_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let parents = db::outcome_groups_by_ids(pool, &parent_ids).await?;
    Ok(parents.into_iter().map(|g| (g.id, g)).collect())
}

async fn check_can_destroy_link(
    pool: &canvas_db::PgPool,
    link: &ContentTagRow,
    outcome: &LearningOutcomeRow,
) -> Result<(bool, bool), Fallback> {
    let other_link = db::outcome_has_other_link(
        pool,
        &link.context_type,
        link.context_id,
        outcome.id,
        link.id,
    )
    .await?;
    if other_link {
        return Ok((true, false));
    }
    let native = outcome.context_type.as_deref() == Some(link.context_type.as_str())
        && outcome.context_id == Some(link.context_id);
    let align_filter = if native {
        None
    } else {
        Some((link.context_type.as_str(), link.context_id))
    };
    let has_alignments = db::outcome_has_active_alignments(pool, outcome.id, align_filter).await?;
    Ok((!has_alignments, native))
}

async fn build_links_response(
    call: &Call,
    ctx: &ContextObj,
    me: Option<UserId>,
    links: &[ContentTagRow],
    known_group: Option<&LearningOutcomeGroupRow>,
    outcome_style: &str,
    group_style: &str,
) -> Result<Vec<Value>, Fallback> {
    if links.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let outcome_ids: Vec<i64> = links
        .iter()
        .filter_map(|l| l.content_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let outcomes = db::outcomes_by_ids(pool, &outcome_ids).await?;
    let outcome_map: HashMap<i64, LearningOutcomeRow> =
        outcomes.into_iter().map(|o| (o.id, o)).collect();

    let mut group_map: HashMap<i64, LearningOutcomeGroupRow> = HashMap::new();
    if let Some(kg) = known_group {
        group_map.insert(kg.id, kg.clone());
    }
    let missing_gids: Vec<i64> = links
        .iter()
        .filter_map(|l| l.associated_asset_id)
        .filter(|id| !group_map.contains_key(id))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    for g in db::outcome_groups_by_ids(pool, &missing_gids).await? {
        group_map.insert(g.id, g);
    }

    let group_abbrev = group_style != "full";
    let parent_map = if group_abbrev {
        HashMap::new()
    } else {
        let gs: Vec<LearningOutcomeGroupRow> = group_map.values().cloned().collect();
        load_parent_map(pool, &gs).await?
    };

    // Load policy scope covering context + all owning contexts of outcomes
    let mut gs = scope_for_context(ctx, me);
    for o in outcome_map.values() {
        match (o.context_type.as_deref(), o.context_id) {
            (Some("Account"), Some(aid)) => gs.accounts.push(AccountId(aid)),
            (Some("Course"), Some(cid)) => gs.courses.push(CourseId(cid)),
            _ => {}
        }
    }
    let mut perm = Perm::load(call, gs, &OutcomesRubricsScope::default()).await?;

    let group_can_edit = can_manage_outcomes(&mut perm, ctx, me).await?;
    let updateable = db::updateable_rubrics_outcome_ids(pool, &outcome_ids).await?;

    // Assessed outcomes for links (same context) + globally (for Account-owned outcomes in full style)
    let assessed_for_links = match ctx.context_pair() {
        Some((ct, cid)) => db::assessed_outcome_ids(pool, &outcome_ids, Some((ct, cid))).await?,
        None => HashSet::new(),
    };
    let outcome_abbrev = outcome_style == "abbrev";
    let assessed_global = if !outcome_abbrev {
        db::assessed_outcome_ids(pool, &outcome_ids, None).await?
    } else {
        HashSet::new()
    };
    let mastery_scales_enabled = if !outcome_abbrev {
        let root_id = ctx.root_account_id(call.ctx.domain_root_account.id);
        perm.account_feature_enabled(root_id, "account_level_mastery_scales")
            .await?
            || perm
                .account_feature_enabled(
                    call.ctx.domain_root_account.id,
                    "account_level_mastery_scales",
                )
                .await?
    } else {
        false
    };
    let scale_opts = if !outcome_abbrev && mastery_scales_enabled && !matches!(ctx, ContextObj::Global)
    {
        let m = resolved_outcome_calculation_method(call, &perm, ctx).await?;
        let prof = resolved_outcome_proficiency(call, &perm, ctx).await?;
        Some(MasteryScaleOpts {
            calculation_method: m.as_ref().map(|x| x.calculation_method.clone()),
            calculation_int: m.and_then(|x| x.calculation_int),
            proficiency: prof,
        })
    } else {
        None
    };

    let mut friendly_descriptions = HashMap::new();
    if !outcome_abbrev && !matches!(ctx, ContextObj::Global) {
        let root_id = ctx.root_account_id(call.ctx.domain_root_account.id);
        if perm
            .account_feature_enabled(root_id, "improved_outcomes_management")
            .await?
            && perm
                .site_admin_feature_enabled("outcomes_friendly_description")
                .await?
        {
            let (acct_id, course_id) = match ctx {
                ContextObj::Account(a) => (a.id, None),
                ContextObj::Course(c) => (c.account_id, Some(c.id)),
                ContextObj::Global => unreachable!(),
            };
            let chain = db::account_chain_ids(pool, acct_id).await?;
            friendly_descriptions =
                db::friendly_descriptions_for_outcomes(pool, &chain, course_id, &outcome_ids)
                    .await?;
        }
    }

    let add_defaults = call.params.get("add_defaults") == Some("true");
    let opts = OutcomeJsonOpts {
        abbrev: outcome_abbrev,
        add_defaults,
        mastery_scales_enabled,
        scale_opts: scale_opts.as_ref(),
        assessed_outcomes: Some(&assessed_for_links),
        updateable_rubrics: &updateable,
        friendly_descriptions: &friendly_descriptions,
        rating_percents: None,
    };

    let mut out = Vec::with_capacity(links.len());
    for link in links {
        let Some(oid) = link.content_id else { continue };
        let Some(gid) = link.associated_asset_id else { continue };
        let Some(outcome) = outcome_map.get(&oid) else { continue };
        let Some(group) = group_map.get(&gid) else { continue };
        let parent = group
            .learning_outcome_group_id
            .and_then(|pid| parent_map.get(&pid));
        let outcome_can_edit = can_edit_outcome(&mut perm, outcome, me).await?;
        let can_unlink = if link.workflow_state != "deleted" {
            let can_destroy = if group_can_edit {
                check_can_destroy_link(pool, link, outcome).await?.0
            } else {
                false
            };
            Some(group_can_edit && can_destroy)
        } else {
            None
        };
        let link_assessed = assessed_for_links.contains(&outcome.id);
        let outcome_assessed = assessed_global.contains(&outcome.id);
        out.push(outcome_link_json(
            link,
            group,
            parent,
            outcome,
            group_can_edit,
            outcome_can_edit,
            can_unlink,
            link_assessed,
            outcome_assessed,
            &opts,
            group_abbrev,
        )?);
    }
    Ok(out)
}

// ---- Actions ----

async fn redirect(call: Call, scope: ScopeKind, raw_ctx_id: Option<String>) -> Outcome {
    let ctx = match load_context(&call, scope, raw_ctx_id.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_read_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let group = match db::find_root_outcome_group(pool, ctx.context_pair()).await? {
        Some(g) => g,
        None => {
            let root_acct = match &ctx {
                ContextObj::Global => 0,
                other => other.root_account_id(call.ctx.domain_root_account.id),
            };
            let mut tx = canvas_db::shards::begin_translated(pool, ctx.context_pair().map_or(0, |c| c.1)).await?;
            let root = writes::create_outcome_group(
                &mut *tx,
                ctx.context_pair(),
                None,
                ctx.name(),
                None,
                None,
                root_acct,
                call.ctx.clock.now_naive(),
            )
            .await?;
            tx.commit().await?;
            root
        }
    };

    let loc = format!(
        "{}/api/v1/{}/outcome_groups/{}",
        call.origin,
        ctx.api_segment(),
        group.id
    );
    let mut res = (StatusCode::FOUND, "").into_response();
    let h = res.headers_mut();
    h.insert(
        header::LOCATION,
        HeaderValue::from_str(&loc).map_err(crate::api::Fallback::after_write)?,
    );
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    Ok(res)
}

async fn index(call: Call, scope: ScopeKind, raw_ctx_id: Option<String>) -> Outcome {
    let ctx = match load_context(&call, scope, raw_ctx_id.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_read_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    let can_edit = can_manage_outcomes(&mut perm, &ctx, me).await?;
    let pool = call.ctx.app.db.default_pool();
    let groups = db::list_context_outcome_groups(pool, ctx.context_pair()).await?;
    let Some(page) = Page::from_params(&call.params, groups.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&groups);
    let parents = load_parent_map(pool, slice).await?;
    let base_url = format!("{}/api/v1/{}/outcome_groups", call.origin, ctx.api_segment());
    let link = page.link_header(&base_url, &call.params);

    let out: Vec<Value> = slice
        .iter()
        .map(|g| {
            let p = g.learning_outcome_group_id.and_then(|pid| parents.get(&pid));
            outcome_group_json(g, p, can_edit, false)
        })
        .collect();
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

// Api.paginate sets Link before serializing. Keep that header even if
// a missing outcome owner raises and the normal API rescue renders a 500.
async fn serve_links(app: AppState, req: Request, scope: ScopeKind, id: String) -> Response {
    let mut link = None;
    let res = api::serve(app, req, |call| link_index(call, scope, id, &mut link)).await;
    match link {
        Some(header) => api::with_link(res, &header),
        None => res,
    }
}

async fn link_index(call: Call, scope: ScopeKind, raw_ctx_id: String, link: &mut Option<String>) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_read_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    let (ct, cid) = ctx.context_pair().unwrap();
    let pool = call.ctx.app.db.default_pool();
    let all_links = db::context_outcome_links(pool, ct, cid).await?;
    let Some(page) = Page::from_params(&call.params, all_links.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let base_url = format!(
        "{}/api/v1/{}/outcome_group_links",
        call.origin,
        ctx.api_segment()
    );
    *link = Some(page.link_header(&base_url, &call.params));
    let ostyle = call.params.get("outcome_style").unwrap_or("abbrev");
    let gstyle = call.params.get("outcome_group_style").unwrap_or("abbrev");
    let out = build_links_response(&call, &ctx, me, page.slice(&all_links), None, ostyle, gstyle).await?;
    Ok(call.json(Value::Array(out)))
}

async fn show(call: Call, scope: ScopeKind, raw_ctx_id: Option<String>, raw_id: String) -> Outcome {
    let ctx = match load_context(&call, scope, raw_ctx_id.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_read_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    let gid = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = db::find_active_outcome_group(pool, gid, ctx.context_pair()).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let can_edit = can_manage_outcomes(&mut perm, &ctx, me).await?;
    let parents = load_parent_map(pool, std::slice::from_ref(&group)).await?;
    let parent = group.learning_outcome_group_id.and_then(|pid| parents.get(&pid));
    Ok(call.json(outcome_group_json(&group, parent, can_edit, false)))
}

async fn subgroups(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: Option<String>,
    raw_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, raw_ctx_id.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_read_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    let gid = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = db::find_active_outcome_group(pool, gid, ctx.context_pair()).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let children = db::child_outcome_groups(pool, group.id).await?;
    let Some(page) = Page::from_params(&call.params, children.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let can_edit = can_manage_outcomes(&mut perm, &ctx, me).await?;
    let base_url = format!(
        "{}/api/v1/{}/outcome_groups/{}/subgroups",
        call.origin,
        ctx.api_segment(),
        group.id
    );
    let link = page.link_header(&base_url, &call.params);
    let out: Vec<Value> = page
        .slice(&children)
        .iter()
        .map(|g| outcome_group_json(g, None, can_edit, true))
        .collect();
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn outcomes(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: Option<String>,
    raw_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, raw_ctx_id.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_read_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    let gid = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = db::find_active_outcome_group(pool, gid, ctx.context_pair()).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let all_links = db::child_outcome_links(pool, group.id).await?;
    let Some(page) = Page::from_params(&call.params, all_links.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let base_url = format!(
        "{}/api/v1/{}/outcome_groups/{}/outcomes",
        call.origin,
        ctx.api_segment(),
        group.id
    );
    let link = page.link_header(&base_url, &call.params);
    let ostyle = call.params.get("outcome_style").unwrap_or("abbrev");
    let out = build_links_response(
        &call,
        &ctx,
        me,
        page.slice(&all_links),
        Some(&group),
        ostyle,
        "abbrev",
    )
    .await?;
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn create(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: Option<String>,
    raw_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, raw_ctx_id.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_manage_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    let gid = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(parent) = db::find_active_outcome_group(pool, gid, ctx.context_pair()).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let title = call.params.get("title").unwrap_or("");
    if title.trim().is_empty() || title.chars().count() > 255 {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
    }
    let description_owned: Option<String> = match call.params.get("description") {
        Some(d) => Some(crate::user_content::sanitize(d)?),
        None => None,
    };
    let description = description_owned.as_deref();
    if description.is_some_and(|d| d.chars().count() > 65535) {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
    }
    let vendor_guid = call.params.get("vendor_guid");
    if vendor_guid.is_some_and(|v| v.chars().count() > 255) {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
    }

    let root_acct = match &ctx {
        ContextObj::Global => 0,
        other => other.root_account_id(call.ctx.domain_root_account.id),
    };
    // `LinkedAttachmentHandler` after_save on `description`
    let assoc = crate::user_content::plan_associations(
        &crate::user_content::Req::from(&call),
        description,
        &crate::user_content::Owner {
            class: "LearningOutcomeGroup",
            id: None,
            context: ctx.context_pair(),
            root_account_id: Some(root_acct),
            concern: None,
        },
        me.map(|u| u.0),
    )
    .await?;
    let mut tx = canvas_db::shards::begin_translated(pool, ctx.context_pair().map_or(0, |c| c.1)).await?;
    let child = writes::create_outcome_group(
        &mut *tx,
        ctx.context_pair(),
        Some(parent.id),
        title,
        description,
        vendor_guid,
        root_acct,
        call.ctx.clock.now_naive(),
    )
    .await?;
    tx.commit().await?;
    assoc.apply(&crate::user_content::Req::from(&call), child.id).await?;
    Ok(call.json(outcome_group_json(&child, Some(&parent), true, false)))
}

async fn is_ancestor(
    pool: &canvas_db::PgPool,
    ctx: Option<(&str, i64)>,
    node_id: i64,
    candidate_ancestor_id: i64,
) -> Result<bool, Fallback> {
    let mut cur = Some(node_id);
    let mut seen = HashSet::new();
    while let Some(id) = cur {
        if id == candidate_ancestor_id {
            return Ok(true);
        }
        if !seen.insert(id) {
            break;
        }
        cur = db::find_active_outcome_group(pool, id, ctx)
            .await?
            .and_then(|g| g.learning_outcome_group_id);
    }
    Ok(false)
}

async fn update(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: Option<String>,
    raw_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, raw_ctx_id.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_manage_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    let gid = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = db::find_active_outcome_group(pool, gid, ctx.context_pair()).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if group.learning_outcome_group_id.is_none() {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
    }
    let sanitized_desc: Option<String> = match call.params.get("description") {
        Some(d) => Some(crate::user_content::sanitize(d)?),
        None => None,
    };

    let new_title = if call.params.has("title") {
        call.params.get("title").unwrap_or("").to_string()
    } else {
        group.title.clone()
    };
    let new_desc = if call.params.has("description") {
        sanitized_desc
    } else {
        group.description.clone()
    };
    let new_vg = if call.params.has("vendor_guid") {
        call.params.get("vendor_guid").map(str::to_string)
    } else {
        group.vendor_guid.clone()
    };

    let mut new_parent_id = group.learning_outcome_group_id;
    if let Some(raw_pid) = call.params.get("parent_outcome_group_id") {
        let pid = parse_id(raw_pid)?;
        if Some(pid) != group.learning_outcome_group_id {
            let Some(new_parent) =
                db::find_active_outcome_group(pool, pid, ctx.context_pair()).await?
            else {
                return Ok(call.error(ApiError::NotFound));
            };
            if is_ancestor(pool, ctx.context_pair(), new_parent.id, group.id).await? {
                return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
            }
            new_parent_id = Some(new_parent.id);
        }
    }

    let mut errs = Map::new();
    if new_title.trim().is_empty() {
        errs.insert("title".into(), json!(["can't be blank"]));
    } else if new_title.chars().count() > 255 {
        errs.insert("title".into(), json!(["is too long (maximum is 255 characters)"]));
    }
    if let Some(ref desc) = new_desc {
        if desc.chars().count() > 65535 {
            errs.insert(
                "description".into(),
                json!(["is too long (maximum is 65535 characters)"]),
            );
        }
    }
    if let Some(ref vg) = new_vg {
        if vg.chars().count() > 255 {
            errs.insert("vendor_guid".into(), json!(["is too long (maximum is 255 characters)"]));
        }
    }
    if !errs.is_empty() {
        let mut wrapped = Map::new();
        for (k, v) in errs {
            let items: Vec<Value> = match v {
                Value::Array(arr) => arr
                    .into_iter()
                    .map(|m| {
                        let s = m.as_str().unwrap_or("").to_string();
                        json!({ "attribute": k, "type": s, "message": s })
                    })
                    .collect(),
                other => vec![other],
            };
            wrapped.insert(k, Value::Array(items));
        }
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(wrapped) }),
        )));
    }

    // `LinkedAttachmentHandler`: only when `description` changes
    let assoc = if new_desc.as_deref() != group.description.as_deref() {
        Some(
            crate::user_content::plan_associations(
                &crate::user_content::Req::from(&call),
                new_desc.as_deref(),
                &crate::user_content::Owner {
                    class: "LearningOutcomeGroup",
                    id: Some(group.id),
                    context: ctx.context_pair(),
                    root_account_id: Some(group_root_account(&ctx, &call)),
                    concern: None,
                },
                call.ctx.login.as_ref().map(|l| l.user.id),
            )
            .await?,
        )
    } else {
        None
    };
    let updated = writes::update_outcome_group(
        pool,
        group.id,
        &new_title,
        new_desc.as_deref(),
        new_vg.as_deref(),
        new_parent_id,
        call.ctx.clock.now_naive(),
    )
    .await?;
    if let Some(a) = assoc {
        a.apply(&crate::user_content::Req::from(&call), updated.id).await?;
    }
    let parents = load_parent_map(pool, std::slice::from_ref(&updated)).await?;
    let parent = updated
        .learning_outcome_group_id
        .and_then(|pid| parents.get(&pid));
    Ok(call.json(outcome_group_json(&updated, parent, true, false)))
}

async fn collect_group_tree(
    pool: &canvas_db::PgPool,
    group_id: i64,
    groups_out: &mut Vec<i64>,
    links_out: &mut Vec<ContentTagRow>,
) -> Result<(), Fallback> {
    let links = db::child_outcome_links(pool, group_id).await?;
    links_out.extend(links);
    let children = db::child_outcome_groups(pool, group_id).await?;
    for c in children {
        Box::pin(collect_group_tree(pool, c.id, groups_out, links_out)).await?;
    }
    groups_out.push(group_id);
    Ok(())
}

async fn destroy(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: Option<String>,
    raw_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, raw_ctx_id.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_manage_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    let gid = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = db::find_active_outcome_group(pool, gid, ctx.context_pair()).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if group.learning_outcome_group_id.is_none() {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
    }

    let mut group_ids = Vec::new();
    let mut all_links = Vec::new();
    collect_group_tree(pool, group.id, &mut group_ids, &mut all_links).await?;

    // If there are links to delete, fall back when any might have complex side effects or verify can_destroy
    let now = call.ctx.clock.now_naive();
    let mut link_actions: Vec<(i64, Option<i64>)> = Vec::new();
    let deleting_tag_ids: Vec<i64> = all_links.iter().map(|l| l.id).collect();
    for link in &all_links {
        let Some(oid) = link.content_id else { continue };
        let Some(outcome) = db::find_active_outcome(pool, oid).await? else { continue };
        // Check if any link OUTSIDE `deleting_tag_ids` remains in this context
        let has_remaining = db::outcome_has_other_link_outside(
            pool,
            &link.context_type,
            link.context_id,
            oid,
            &deleting_tag_ids,
        )
        .await?;

        if !has_remaining {
            let native = outcome.context_type.as_deref() == Some(link.context_type.as_str())
                && outcome.context_id == Some(link.context_id);
            let align_filter = if native {
                None
            } else {
                Some((link.context_type.as_str(), link.context_id))
            };
            if db::outcome_has_active_alignments(pool, oid, align_filter).await? {
                let msg = format!(
                    "Outcome '{}' cannot be deleted because it is aligned to content.",
                    outcome.short_description
                );
                return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, Value::String(msg))));
            }
            link_actions.push((link.id, native.then_some(oid)));
        } else {
            link_actions.push((link.id, None));
        }
    }

    for (tag_id, destroy_oid) in link_actions {
        writes::soft_delete_outcome_link(pool, tag_id, destroy_oid, now).await?;
    }
    for dg in group_ids {
        writes::soft_delete_outcome_group(pool, dg, now).await?;
    }

    let parents = load_parent_map(pool, std::slice::from_ref(&group)).await?;
    let parent = group.learning_outcome_group_id.and_then(|pid| parents.get(&pid));
    Ok(call.json(outcome_group_json(&group, parent, true, false)))
}

async fn link(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: Option<String>,
    raw_id: String,
    raw_outcome_id: Option<String>,
) -> Outcome {
    let ctx = match load_context(&call, scope, raw_ctx_id.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_manage_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    let gid = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = db::find_active_outcome_group(pool, gid, ctx.context_pair()).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let now = call.ctx.clock.now_naive();
    let outcome_id_str = raw_outcome_id.or_else(|| call.params.get("outcome_id").map(str::to_string));

    if let Some(oid_str) = outcome_id_str {
        let oid = parse_id(&oid_str)?;
        if let Some(move_from_str) = call.params.get("move_from") {
            let from_gid = parse_id(move_from_str)?;
            let Some(old_group) =
                db::find_active_outcome_group(pool, from_gid, ctx.context_pair()).await?
            else {
                return Ok(call.error(ApiError::NotFound));
            };
            let Some(existing_link) = db::find_active_outcome_link(pool, old_group.id, oid).await?
            else {
                return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
            };
            let adopted = if existing_link.associated_asset_id == Some(group.id) {
                existing_link
            } else {
                let row = writes::adopt_outcome_link(
                    pool,
                    existing_link.id,
                    group.id,
                    matches!(ctx, ContextObj::Global),
                    now,
                )
                .await?;
                writes::touch_outcome_group_chain(pool, group.id, now).await?;
                if let Some(("Course", cid)) = ctx.context_pair() {
                    canvas_db::assignments_store::touch_course(pool, cid, now).await?;
                }
                row
            };
            let out = build_links_response(&call, &ctx, me, &[adopted], Some(&group), "abbrev", "abbrev")
                .await.map_err(Fallback::after_write)?;
            return Ok(call.json(out.into_iter().next().unwrap_or(Value::Null)));
        }

        // Link existing outcome
        let assoc_accts = match &ctx {
            ContextObj::Account(a) => db::account_chain_ids(pool, a.id).await?,
            ContextObj::Course(c) => db::course_associated_account_ids(pool, c.id).await?,
            ContextObj::Global => vec![],
        };
        let Some(outcome) =
            db::available_outcome_for_context(pool, oid, ctx.context_pair(), &assoc_accts).await?
        else {
            return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
        };

        let link_row = match db::find_active_outcome_link(pool, group.id, outcome.id).await? {
            Some(existing) => existing,
            None => {
                writes::touch_outcome_group_chain(pool, group.id, now).await?;
                if let Some(("Course", cid)) = ctx.context_pair() {
                    canvas_db::assignments_store::touch_course(pool, cid, now).await?;
                }
                let (lct, lcid, lcode, root_acct) = match ctx.context_pair() {
                    Some((ct, cid)) => (
                        ct,
                        cid,
                        format!("{}_{}", ct.to_ascii_lowercase(), cid),
                        ctx.root_account_id(call.ctx.domain_root_account.id),
                    ),
                    None => (
                        "LearningOutcomeGroup",
                        group.id,
                        format!("learning_outcome_group_{}", group.id),
                        0,
                    ),
                };
                writes::create_outcome_link(
                    pool,
                    group.id,
                    outcome.id,
                    &outcome.short_description,
                    lct,
                    lcid,
                    &lcode,
                    root_acct,
                    now,
                )
                .await?
            }
        };
        let out = build_links_response(&call, &ctx, me, &[link_row], Some(&group), "abbrev", "abbrev")
            .await.map_err(Fallback::after_write)?;
        return Ok(call.json(out.into_iter().next().unwrap_or(Value::Null)));
    }

    // write-safety-reset: the link branch above returns
    // Create new outcome & link into group
    let description_owned: Option<String> = match call.params.get("description") {
        Some(d) => Some(crate::user_content::sanitize(d)?),
        None => None,
    };

    let title = call.params.get("title").unwrap_or("");
    let display_name = call.params.get("display_name");
    let description = description_owned.as_deref();
    let vendor_guid = call.params.get("vendor_guid");

    let root_for_ff = ctx.root_account_id(call.ctx.domain_root_account.id);
    let new_decaying_ff = perm
        .account_feature_enabled(root_for_ff, "outcomes_new_decaying_average_calculation")
        .await?;

    let mut calc_method = match call.params.get("calculation_method") {
        Some(m) => m.to_string(),
        None => {
            if new_decaying_ff {
                "standard_decaying_average".to_string()
            } else {
                "decaying_average".to_string()
            }
        }
    };
    if new_decaying_ff && calc_method == "weighted_average" {
        calc_method = "decaying_average".to_string();
    } else if !new_decaying_ff && calc_method == "standard_decaying_average" {
        calc_method = "decaying_average".to_string();
    }

    let calc_int = if call.params.has("calculation_method") {
        if let Some(p) = call.params.value("calculation_int") {
            match p {
                Param::Null => None,
                other => other
                    .text()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| api::paginate::ruby_to_i(s) as i16),
            }
        } else {
            default_calculation_int(&calc_method)
        }
    } else {
        default_calculation_int(&calc_method)
    };

    let mut errs = Map::new();
    if title.trim().is_empty() {
        errs.insert("short_description".into(), json!(["can't be blank"]));
    } else if title.chars().count() > 255 {
        errs.insert(
            "short_description".into(),
            json!(["is too long (maximum is 255 characters)"]),
        );
    }
    if vendor_guid.is_some_and(|v| v.chars().count() > 255) {
        errs.insert("vendor_guid".into(), json!(["is too long (maximum is 255 characters)"]));
    }
    if display_name.is_some_and(|v| v.chars().count() > 255) {
        errs.insert("display_name".into(), json!(["is too long (maximum is 255 characters)"]));
    }
    if description.is_some_and(|d| d.chars().count() > 65535) {
        errs.insert(
            "description".into(),
            json!(["is too long (maximum is 65535 characters)"]),
        );
    }
    if !CALCULATION_METHODS.contains(&calc_method.as_str()) {
        errs.insert(
            "calculation_method".into(),
            json!([
                "calculation_method must be one of the following: [\"decaying_average\", \"weighted_average\", \"standard_decaying_average\", \"n_mastery\", \"highest\", \"latest\", \"average\"]"
            ]),
        );
    } else if let Err(msg) = valid_calculation_int(&calc_method, calc_int) {
        errs.insert("calculation_int".into(), json!([msg]));
    }
    if !errs.is_empty() {
        let mut wrapped = Map::new();
        for (k, v) in errs {
            let items: Vec<Value> = match v {
                Value::Array(arr) => arr
                    .into_iter()
                    .map(|m| {
                        let s = m.as_str().unwrap_or("").to_string();
                        json!({ "attribute": k, "type": s, "message": s })
                    })
                    .collect(),
                other => vec![other],
            };
            wrapped.insert(k, Value::Array(items));
        }
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(wrapped) }),
        )));
    }

    let data_yaml = if let Some(rp) = call.params.value("ratings") {
        let ratings = parse_ratings_param(rp)?;
        if ratings.is_empty() && call.params.get("mastery_points").is_none() {
            return Err(Fallback::nil_method("[]"));
        }
        let pp = ratings.first().map(|r| r.points);
        let mp = call
            .params
            .get("mastery_points")
            .map(ruby_to_f)
            .or(pp);
        let crit = OutcomeCriterion {
            description: title.to_string(),
            ratings,
            mastery_points: mp,
            points_possible: pp,
        };
        Some(crit.encode_into_data(None)?)
    } else {
        None
    };

    let (oct, ocid, ocode, root_ids) = match ctx.context_pair() {
        Some((ct, cid)) => (
            Some(ct),
            Some(cid),
            Some(format!("{}_{}", ct.to_ascii_lowercase(), cid)),
            vec![ctx.root_account_id(call.ctx.domain_root_account.id)],
        ),
        None => (None, None, None, vec![]),
    };
    let assoc = crate::user_content::plan_associations(
        &crate::user_content::Req::from(&call),
        description,
        &crate::user_content::Owner {
            class: "LearningOutcome",
            id: None,
            context: ctx.context_pair(),
            root_account_id: root_ids.first().copied(),
            concern: None,
        },
        call.ctx.login.as_ref().map(|l| l.user.id),
    )
    .await?;
    let owner = ctx.context_pair().map_or(group.id, |c| c.1);
    let mut tx = canvas_db::shards::begin_translated(pool, owner).await?;
    let outcome = writes::create_outcome(
        &mut *tx,
        &NewOutcome {
            context_type: oct,
            context_id: ocid,
            context_code: ocode.as_deref(),
            short_description: title,
            display_name,
            description,
            vendor_guid,
            data: data_yaml.as_deref(),
            calculation_method: &calc_method,
            calculation_int: calc_int,
            root_account_ids: &root_ids,
            now,
        },
    )
    .await?;
    writes::touch_outcome_group_chain_on(&mut tx, group.id, now).await?;
    let (lct, lcid, lcode, lroot) = match ctx.context_pair() {
        Some((ct, cid)) => (
            ct,
            cid,
            format!("{}_{}", ct.to_ascii_lowercase(), cid),
            ctx.root_account_id(call.ctx.domain_root_account.id),
        ),
        None => (
            "LearningOutcomeGroup",
            group.id,
            format!("learning_outcome_group_{}", group.id),
            0,
        ),
    };
    let link_row = writes::create_outcome_link(
        &mut *tx,
        group.id,
        outcome.id,
        &outcome.short_description,
        lct,
        lcid,
        &lcode,
        lroot,
        now,
    )
    .await?;
    tx.commit().await?;
    assoc.apply(&crate::user_content::Req::from(&call), outcome.id).await?;
    if let Some(("Course", cid)) = ctx.context_pair() {
        canvas_db::assignments_store::touch_course(pool, cid, now).await?;
    }

    let out = build_links_response(&call, &ctx, me, &[link_row], Some(&group), "abbrev", "abbrev")
        .await.map_err(Fallback::after_write)?;
    Ok(call.json(out.into_iter().next().unwrap_or(Value::Null)))
}

async fn unlink(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: Option<String>,
    raw_id: String,
    raw_outcome_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, raw_ctx_id.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_manage_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    let gid = parse_id(&raw_id)?;
    let oid = parse_id(&raw_outcome_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = db::find_active_outcome_group(pool, gid, ctx.context_pair()).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(mut link_row) = db::find_active_outcome_link(pool, group.id, oid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(outcome) = db::find_active_outcome(pool, oid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let (can_destroy, should_destroy_outcome) = check_can_destroy_link(pool, &link_row, &outcome).await?;
    if !can_destroy {
        let msg = format!(
            "Outcome '{}' cannot be deleted because it is aligned to content.",
            outcome.short_description
        );
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": msg }),
        )));
    }

    writes::soft_delete_outcome_link(
        pool,
        link_row.id,
        should_destroy_outcome.then_some(outcome.id),
        call.ctx.clock.now_naive(),
    )
    .await?;
    link_row.workflow_state = "deleted".to_string();

    let out = build_links_response(&call, &ctx, me, &[link_row], Some(&group), "abbrev", "abbrev")
        .await.map_err(Fallback::after_write)?;
    Ok(call.json(out.into_iter().next().unwrap_or(Value::Null)))
}

async fn copy_outcome_group_recursive(
    pool: &canvas_db::PgPool,
    conn: &mut sqlx::PgConnection,
    target: &LearningOutcomeGroupRow,
    source: &LearningOutcomeGroupRow,
    ctx: &ContextObj,
    root_acct: i64,
    now: chrono::NaiveDateTime,
) -> Result<LearningOutcomeGroupRow, Fallback> {
    let copy = writes::create_outcome_group(
        &mut *conn,
        ctx.context_pair(),
        Some(target.id),
        &source.title,
        source.description.as_deref(),
        source.vendor_guid.as_deref(),
        root_acct,
        now,
    )
    .await?;

    let child_groups = db::child_outcome_groups(pool, source.id).await?;
    for cg in child_groups {
        Box::pin(copy_outcome_group_recursive(pool, conn, &copy, &cg, ctx, root_acct, now)).await?;
    }

    let child_links = db::child_outcome_links(pool, source.id).await?;
    let mut linked = HashSet::new();
    for link in child_links {
        let Some(oid) = link.content_id else { continue };
        let Some(outcome) = db::find_active_outcome(pool, oid).await? else { continue };
        if linked.insert(oid) {
            let (lct, lcid, lcode, lroot) = match ctx.context_pair() {
                Some((ct, cid)) => (
                    ct,
                    cid,
                    format!("{}_{}", ct.to_ascii_lowercase(), cid),
                    root_acct,
                ),
                None => (
                    "LearningOutcomeGroup",
                    copy.id,
                    format!("learning_outcome_group_{}", copy.id),
                    0,
                ),
            };
            writes::create_outcome_link(
                &mut *conn,
                copy.id,
                outcome.id,
                &outcome.short_description,
                lct,
                lcid,
                &lcode,
                lroot,
                now,
            )
            .await?;
        }
    }

    Ok(copy)
}

async fn import_group(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: Option<String>,
    raw_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, raw_ctx_id.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_manage_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    let gid = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(target_group) = db::find_active_outcome_group(pool, gid, ctx.context_pair()).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let Some(raw_src) = call.params.get("source_outcome_group_id") else {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
    };
    let Ok(src_id) = parse_id(raw_src) else {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
    };
    let Some(source_group) = db::find_active_outcome_group_any(pool, src_id).await? else {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
    };

    // Source has to be global, in same context, or in an associated account
    let source_ok = match (source_group.context_type.as_deref(), source_group.context_id) {
        (None, _) | (_, None) => true,
        (Some(sct), Some(scid)) => match ctx.context_pair() {
            Some((ct, cid)) if ct == sct && cid == scid => true,
            Some(("Account", aid)) if sct == "Account" => {
                db::account_chain_ids(pool, aid).await?.contains(&scid)
            }
            Some(("Course", cid)) if sct == "Account" => {
                db::course_associated_account_ids(pool, cid).await?.contains(&scid)
            }
            _ => false,
        },
    };
    if !source_ok || source_group.learning_outcome_group_id.is_none() {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!("error"))));
    }

    if call.params.boolean("async") {
        let Some((ct, cid)) = ctx.context_pair() else {
            // Global groups have no @context. Progress.create! validates
            // both polymorphic columns before process_job is called.
            return Ok(crate::api::error::record_invalid(
                &call,
                &[
                    ("context_id", "can't be blank", "blank"),
                    ("context_type", "can't be blank", "blank"),
                ],
            ));
        };
        let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
            .await?
            .map(|a| a.id);
        let partial_path = match &ctx {
            ContextObj::Account(a) => {
                if Some(a.id) == site_admin_id {
                    "/api/v1/accounts/site_admin/outcome_groups".to_string()
                } else {
                    format!("/api/v1/accounts/{}/outcome_groups", a.id)
                }
            }
            ContextObj::Course(c) => format!("/api/v1/courses/{}/outcome_groups", c.id),
            ContextObj::Global => "/api/v1/global/outcome_groups".to_string(),
        };
        let now = call.ctx.clock.now_naive();
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let shard_id = canvas_jobs::ruby::shard_id_from_default(default_shard);
        let mut conn = pool.acquire().await?;
        let progress = canvas_jobs::progress::create(
            &mut conn,
            "import_outcome_group",
            ct,
            cid,
            call.ctx.login.as_ref().map(|l| l.user.id),
            now,
        )
        .await?;
        let opts = canvas_jobs::ruby::progress_job_options(shard_id);
        canvas_jobs::ruby::progress_process_job(
            &mut conn,
            &progress,
            canvas_jobs::ruby::Target::Class("OutcomeGroupsApiController".into()),
            "add_outcome_group_async",
            vec![
                canvas_jobs::ruby::RubyValue::ActiveRecord {
                    class: "LearningOutcomeGroup".into(),
                    id: target_group.id,
                },
                canvas_jobs::ruby::RubyValue::ActiveRecord {
                    class: "LearningOutcomeGroup".into(),
                    id: source_group.id,
                },
                canvas_jobs::ruby::RubyValue::Str(partial_path),
            ],
            vec![],
            opts,
            false,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        return Ok(call.json(progress.json(None, &call.origin)));
    }

    let root_acct = match &ctx {
        ContextObj::Global => 0,
        other => other.root_account_id(call.ctx.domain_root_account.id),
    };
    let now = call.ctx.clock.now_naive();
    let mut tx = canvas_db::shards::begin_translated(pool, ctx.context_pair().map_or(0, |c| c.1)).await?;
    let copy = copy_outcome_group_recursive(pool, &mut tx, &target_group, &source_group, &ctx, root_acct, now)
        .await?;
    writes::touch_outcome_group_chain_on(&mut tx, target_group.id, now).await?;
    tx.commit().await?;
    Ok(call.json(outcome_group_json(&copy, Some(&target_group), true, false)))
}

/// `LearningOutcomeGroup#root_account_id` for its association rows.
fn group_root_account(ctx: &ContextObj, call: &Call) -> i64 {
    ctx.root_account_id(call.ctx.domain_root_account.id)
}

// ---- account_chain ----

pub async fn course_account_chain(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| account_chain(call, ScopeKind::Course, cid)).await
}
pub async fn account_account_chain(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| account_chain(call, ScopeKind::Account, aid)).await
}

/// `OutcomeGroupsApiController#account_chain`: each account above the
/// context with its root outcome group, paginated.
async fn account_chain(call: Call, scope: ScopeKind, raw_ctx_id: String) -> Outcome {
    // logged out, the API's `require_user`-style refusal comes before the context lookup
    if call.ctx.login.is_none() {
        return Ok(unauthorized(&call));
    }
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !can_manage_outcomes(&mut perm, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }
    // the description is translated
    let which = match &ctx {
        ContextObj::Course(_) => crate::routes::grading_config::context::Which::Course,
        _ => crate::routes::grading_config::context::Which::Account,
    };
    let gctx = crate::routes::grading_config::context::load_context(&call, which, &raw_ctx_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let locale = gctx.locale(&call).await?;
    let description = crate::i18n::t(
        &locale,
        "outcome_groups_api.account_group_description",
        "Account level outcomes group.",
        &[],
    );
    let pool = call.ctx.app.db.default_pool();
    let ids = match &ctx {
        ContextObj::Account(a) => db::account_chain_ids(pool, a.id).await?.into_iter().skip(1).collect::<Vec<_>>(),
        ContextObj::Course(c) => db::account_chain_ids(pool, c.account_id).await?,
        ContextObj::Global => unreachable!("account_chain is called for a Course or an Account"),
    };
    // `account_chain.map!` runs `a.root_outcome_group` (find or create) for
    // every account before `Api.paginate` reads the page
    let mut all = Vec::new();
    for id in &ids {
        let acct = db::find_account(pool, *id).await?.ok_or(Fallback::NOT_FOUND)?;
        let g = match db::find_root_outcome_group(pool, Some(("Account", *id))).await? {
            Some(g) => g,
            None => {
                let root_acct = acct.root_account_id.filter(|&r| r != 0).unwrap_or(*id);
                writes::create_outcome_group(
                    pool,
                    Some(("Account", *id)),
                    None,
                    acct.name.as_deref().unwrap_or("ROOT"),
                    None,
                    None,
                    root_acct,
                    call.ctx.clock.now_naive(),
                )
                .await?
            }
        };
        let base = format!("/api/v1/accounts/{id}/outcome_groups/{}", g.id);
        all.push(json!({
            "id": g.id,
            "title": acct.name,
            "description": description,
            "dontImport": true,
            "url": base,
            "subgroups_url": format!("{base}/subgroups"),
            "outcomes_url": format!("{base}/outcomes"),
        }));
    }
    let page = Page::from_params(&call.params, ids.len()).ok_or(Fallback::INVALID_PAGE)?;
    let path = format!("/api/v1/{}/outcome_groups/account_chain", ctx.api_segment());
    let link = page.link_header(&path, &call.params);
    let mut res = call.json(Value::Array(page.slice(&all).to_vec()));
    // `link_header` percent-encodes the params, so the value is always valid
    if !link.is_empty()
        && let Ok(v) = HeaderValue::from_str(&link)
    {
        res.headers_mut().insert(header::LINK, v);
    }
    Ok(res)
}

/// OutcomeGroupsApiController.add_outcome_group_async.
pub async fn import_group_job(
    env: &canvas_jobs::worker::Env<'_>,
    call: &canvas_jobs::registry::Call,
) -> Result<(), canvas_jobs::worker::JobError> {
    use canvas_core::yaml::{self, RubyValue as R};
    use canvas_jobs::worker::JobError;
    let [
        R::ActiveRecord {
            class: p,
            id: progress,
        },
        R::ActiveRecord {
            class: t,
            id: target,
        },
        R::ActiveRecord {
            class: s,
            id: source,
        },
        R::Str(path),
    ] = call.args.as_slice()
    else {
        return Err(JobError::new("Invalid outcome group import"));
    };
    if p != "Progress" || t != "LearningOutcomeGroup" || s != t {
        return Err(JobError::new("Invalid outcome group records"));
    }
    let pool = env.pool;
    let now = env.now();
    let target = db::find_active_outcome_group_any(pool, *target)
        .await?
        .ok_or_else(|| JobError::not_found(t))?;
    let source = db::find_active_outcome_group_any(pool, *source)
        .await?
        .ok_or_else(|| JobError::not_found(s))?;
    let ctx = match (target.context_type.as_deref(), target.context_id) {
        (Some("Course"), Some(id)) => ContextObj::Course(
            db::find_course(pool, id)
                .await?
                .ok_or_else(|| JobError::not_found("Course"))?,
        ),
        (Some("Account"), Some(id)) => ContextObj::Account(
            db::find_account(pool, id)
                .await?
                .ok_or_else(|| JobError::not_found("Account"))?,
        ),
        (None, None) => ContextObj::Global,
        _ => return Err(JobError::new("Invalid group context")),
    };
    let mut tx = canvas_db::shards::begin_translated(pool, target.id).await?;
    let copy = copy_outcome_group_recursive(
        pool,
        &mut tx,
        &target,
        &source,
        &ctx,
        ctx.root_account_id(0),
        now,
    )
    .await
    .map_err(|e| JobError::new(e.0))?;
    writes::touch_outcome_group_chain_on(&mut tx, target.id, now).await?;
    match ctx {
        ContextObj::Course(course) => {
            sqlx::query("UPDATE courses SET updated_at=$2 WHERE id=$1")
                .bind(course.id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        }
        ContextObj::Account(account) => {
            sqlx::query("UPDATE accounts SET updated_at=$2 WHERE id=$1")
                .bind(account.id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        }
        ContextObj::Global => {}
    }
    let results = yaml::encode_ruby(&R::Hash(vec![
        (R::Symbol("outcome_group_id".into()), R::Int(copy.id)),
        (
            R::Symbol("outcome_group_url".into()),
            R::Str(format!("{path}/{}", copy.id)),
        ),
    ]));
    canvas_jobs::progress::set_results(&mut tx, *progress, &results, now).await?;
    tx.commit().await?;
    Ok(())
}
