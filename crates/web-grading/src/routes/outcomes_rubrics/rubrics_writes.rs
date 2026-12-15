//! Write handlers for `RubricsController` and `RubricAssociationsController`:
//! - `POST   /courses/{course_id}/rubrics` & `/accounts/{account_id}/rubrics` & `/api/v1/courses/{course_id}/rubrics`
//! - `PUT    /courses/{course_id}/rubrics/{id}` & `PATCH` & `/accounts/{account_id}/rubrics/{id}` & `/api/v1/courses/{course_id}/rubrics/{id}`
//! - `DELETE /courses/{course_id}/rubrics/{id}` & `/accounts/{account_id}/rubrics/{id}` & `/api/v1/courses/{course_id}/rubrics/{id}`
//! - `POST   /courses/{course_id}/rubric_associations` & `/api/v1/courses/{course_id}/rubric_associations`

pub use canvas_web_core::routes::outcomes_rubrics::rubrics_writes::*;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::Value as Yaml;
use canvas_db::outcomes_rubrics_writes as writes;
use canvas_db::outcomes_rubrics_writes::{NewRubric, RubricAssociationFullRow, RubricCriterionInput, RubricFullRow, UpsertRubricAssociation};
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::outcomes_rubrics_facts::{OutcomesRubricsScope, load as load_or};
use serde_json::{Map, Value, json};

use super::common::{ContextObj, Outcome, Perm, ScopeKind, load_context, parse_id, require_user, scope_for_context, unauthorized, unauthorized_in};
use crate::AppState;
use crate::api;
use crate::api::{Call, Fallback, Param};

// ---- Route entrypoints ----

pub async fn course_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_or_update(call, ScopeKind::Course, cid, None, false)).await
}

pub async fn account_create(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_or_update(call, ScopeKind::Account, aid, None, false)).await
}

pub async fn course_api_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_or_update(call, ScopeKind::Course, cid, None, true)).await
}

pub async fn course_update(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        create_or_update(call, ScopeKind::Course, cid, Some(id), false)
    })
    .await
}

pub async fn account_update(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        create_or_update(call, ScopeKind::Account, aid, Some(id), false)
    })
    .await
}

pub async fn course_api_update(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        create_or_update(call, ScopeKind::Course, cid, Some(id), true)
    })
    .await
}

pub async fn course_destroy(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| destroy(call, ScopeKind::Course, cid, id, false)).await
}

pub async fn account_destroy(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| destroy(call, ScopeKind::Account, aid, id, false)).await
}

pub async fn course_api_destroy(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| destroy(call, ScopeKind::Course, cid, id, true)).await
}

pub async fn course_method_override(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let is_json_ct = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"));
    api::serve_json(app, req, move |call| async move {
        if is_json_ct {
            // `Rack::MethodOverride` reads no JSON body, so the POST matches no route
            return Err(Fallback::NO_ROUTE);
        }
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            Some("put") | Some("patch") => create_or_update(call, ScopeKind::Course, cid, Some(id), false).await,
            Some("delete") => destroy(call, ScopeKind::Course, cid, id, false).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

pub async fn account_method_override(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let is_json_ct = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"));
    api::serve_json(app, req, move |call| async move {
        if is_json_ct {
            // `Rack::MethodOverride` reads no JSON body, so the POST matches no route
            return Err(Fallback::NO_ROUTE);
        }
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            Some("put") | Some("patch") => create_or_update(call, ScopeKind::Account, aid, Some(id), false).await,
            Some("delete") => destroy(call, ScopeKind::Account, aid, id, false).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

pub async fn course_assoc_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Course, cid, None, false)).await
}

pub async fn course_api_assoc_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Course, cid, None, true)).await
}

pub async fn course_assoc_update(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Course, cid, Some(id), false)).await
}

pub async fn course_api_assoc_update(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Course, cid, Some(id), true)).await
}

pub async fn account_assoc_create(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Account, aid, None, false)).await
}

pub async fn account_assoc_update(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Account, aid, Some(id), false)).await
}

pub async fn user_assoc_create(State(app): State<AppState>, Path(uid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| user_assoc_upsert(call, uid, None)).await
}

pub async fn user_assoc_update(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| user_assoc_upsert(call, uid, Some(id))).await
}

pub async fn user_assoc_destroy(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| user_assoc_destroy_inner(call, uid, id)).await
}

pub async fn user_create(State(app): State<AppState>, Path(uid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| user_rubric_write(call, uid, None, false)).await
}

pub async fn user_update(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| user_rubric_write(call, uid, Some(id), false)).await
}

pub async fn user_destroy(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| user_rubric_write(call, uid, Some(id), true)).await
}

pub async fn user_method_override(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            // routed, then `require_user`
            Some("put" | "patch" | "delete") if call.ctx.login.is_none() => Err(Fallback::LOGIN_REQUIRED),
            Some("put") | Some("patch") => user_rubric_write(call, uid, Some(id), false).await,
            Some("delete") => user_rubric_write(call, uid, Some(id), true).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

fn value_to_bool(p: Option<&Param>) -> bool {
    match p {
        Some(Param::Bool(b)) => *b,
        Some(Param::Str(s)) | Some(Param::Num(s)) => matches!(
            s.to_ascii_lowercase().as_str(),
            "yes" | "y" | "true" | "t" | "on" | "1"
        ),
        _ => false,
    }
}

/// `Rubric#will_change_with_update?(params)`.
async fn will_change_with_update(
    pool: &canvas_db::PgPool,
    r: &RubricFullRow,
    rparam: &Param,
    ctx: &ContextObj,
) -> Result<bool, Fallback> {
    if let Some(ff) = rparam.get("free_form_criterion_comments").filter(|p| !matches!(p, Param::Null)) {
        if r.free_form_criterion_comments.unwrap_or(false) != (ff.text() == Some("1")) {
            return Ok(true);
        }
    }
    let generated = generate_criteria(pool, rparam, ctx, r.rubric_id.unwrap_or(r.id)).await?;
    if Some(generated.title.as_str()) != r.title.as_deref() || Some(generated.points_possible) != r.points_possible {
        return Ok(true);
    }
    let parse = |raw: &str| crate::api::raised::yaml(raw);
    let new = normalize_criteria(&parse(&criteria_to_yaml(&generated.criteria))?)?;
    let old = match r.data.as_deref().filter(|d| !d.trim().is_empty()) {
        Some(d) => normalize_criteria(&parse(d)?)?,
        None => Norm::Nil,
    };
    Ok(new != old)
}

/// A criteria tree as `Rubric.normalize` compares it (Ruby `==`: `5 == 5.0`).
#[derive(Debug, PartialEq)]
enum Norm {
    Nil,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Norm>),
    Map(std::collections::BTreeMap<String, Norm>),
    /// A symbol, date, time or object: the generated side has none, so it
    /// only ever equals itself.
    Other(Yaml),
}

fn is_blank(v: &Yaml) -> bool {
    match v {
        Yaml::Nil | Yaml::Bool(false) => true,
        Yaml::Str(s) => s.trim().is_empty(),
        Yaml::Array(a) => a.is_empty(),
        Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h) => h.is_empty(),
        _ => false,
    }
}

/// `Rubric.normalize`: `compact_blank`, drop `title` equal to `description`,
/// and `long_description` with `\r\n` as `\n`.
fn normalize_criteria(v: &Yaml) -> Result<Norm, Fallback> {
    Ok(match v {
        Yaml::Nil => Norm::Nil,
        Yaml::Bool(b) => Norm::Bool(*b),
        Yaml::Int(n) => Norm::Num(*n as f64),
        Yaml::Float(f) => Norm::Num(*f),
        Yaml::Str(s) => Norm::Str(s.clone()),
        Yaml::Array(a) => Norm::Arr(a.iter().map(normalize_criteria).collect::<Result<_, _>>()?),
        Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h) => {
            let mut m = std::collections::BTreeMap::new();
            for (k, val) in h {
                let key = crate::api::raised::yaml_key(k)?;
                if is_blank(val) {
                    continue;
                }
                let n = match (key.as_str(), val) {
                    ("long_description", Yaml::Str(s)) => Norm::Str(s.replace("\r\n", "\n")),
                    _ => normalize_criteria(val)?,
                };
                m.insert(key, n);
            }
            if m.get("title").is_some() && m.get("title") == m.get("description") {
                m.remove("title");
            }
            Norm::Map(m)
        }
        Yaml::BigDecimal(_) => v.as_f64().map_or_else(|| Norm::Other(v.clone()), Norm::Num),
        other => Norm::Other(other.clone()),
    })
}

/// RubricsController#can_manage_rubrics_or_association_object?
pub(super) async fn association_access<'a>(
    call: &'a Call,
    ctx: &ContextObj,
    me: Option<UserId>,
    assoc_target: Option<&AssocTarget>,
) -> Result<(Perm<'a>, bool), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // Build policy scope covering context + association object
    let mut gscope = scope_for_context(ctx, me);
    let mut cw_scope = CourseworkScope::default();
    if let Some(target) = assoc_target {
        match target {
            AssocTarget::Course(id, _) => gscope.courses.push(CourseId(*id)),
            AssocTarget::Account(id, _) => gscope.accounts.push(AccountId(*id)),
            AssocTarget::Assignment(a) => {
                gscope.courses.push(CourseId(a.context_id));
                cw_scope.assignments.push(a.id);
            }
        }
    }
    let mut perm = Perm::load(call, gscope, &OutcomesRubricsScope::default()).await?;
    if !cw_scope.assignments.is_empty() {
        load_coursework(pool, &mut perm.facts, &cw_scope).await?;
    }

    // can_manage_rubrics_or_association_object?(@association_object)
    let can_manage_ctx = perm.context_grants(ctx, me, "manage_rubrics").await?;
    let authorized = match assoc_target {
        Some(target) => {
            assoc_target_grants(&mut perm, target, me, "update").await?
                || (assoc_target_grants(&mut perm, target, me, "read").await? && can_manage_ctx)
        }
        None => can_manage_ctx,
    };
    Ok((perm, authorized))
}

async fn create_or_update(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: String,
    raw_rubric_id: Option<String>,
    is_api: bool,
) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let root_account_id = ctx.root_account_id(call.ctx.domain_root_account.id);
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));

    let ra_param = call.params.value("rubric_association");
    let mut assoc_target = load_assoc_target(
        pool,
        &ctx,
        ra_param.and_then(|p| p.get("association_type")).and_then(Param::text),
        ra_param.and_then(|p| p.get("association_id")).and_then(Param::text),
    )
    .await?;

    let (mut perm, authorized) = association_access(&call, &ctx, me, assoc_target.as_ref()).await?;
    if !authorized {
        // `render_unauthorized_action`: the 401 page (or login) off the API
        return if is_api { Ok(unauthorized(&call)) } else { Err(unauthorized_in(&ctx, Some("rubrics"))) };
    }
    let Some(login) = &call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let user_id = login.user.id;

    // Look up optional @association by params[:rubric_association_id]
    let mut existing_assoc: Option<RubricAssociationFullRow> = None;
    if let Some(raw_ra_id) = call
        .params
        .get("rubric_association_id")
        .filter(|s| !s.trim().is_empty())
    {
        if let Ok(ra_id) = parse_id(raw_ra_id) {
            existing_assoc = writes::find_rubric_association_in_context(pool, ct, cid, ra_id).await?;
        }
    }
    if assoc_target.is_none() {
        if let Some(ref ea) = existing_assoc {
            assoc_target = load_assoc_target(
                pool,
                &ctx,
                Some(&ea.association_type),
                Some(&ea.association_id.to_string()),
            )
            .await?;
        }
    }
    // Look up existing @rubric
    let parsed_id = match raw_rubric_id.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => Some(parse_id(s)?),
        None => None,
    };
    let mut existing_rubric: Option<RubricFullRow> = None;
    if let Some(rid) = parsed_id {
        if let Some(ref ea) = existing_assoc {
            if let Some(r) = writes::find_rubric_full(pool, ea.rubric_id).await? {
                if ea.rubric_id == rid
                    || r.migration_id.as_deref() == Some(&format!("cloned_from_{rid}"))
                {
                    existing_rubric = Some(r);
                }
            }
        }
        if existing_rubric.is_none() {
            existing_rubric = writes::find_rubric_in_context(pool, ct, cid, rid).await?;
        }
    }
    if let (Some(ea), Some(er)) = (&existing_assoc, &existing_rubric) {
        if ea.rubric_id != er.id {
            existing_assoc = None;
        }
    } else if existing_rubric.is_none() {
        existing_assoc = None;
    }

    // Load policy rows for existing rubric / association if present
    let mut or_scope = OutcomesRubricsScope::default();
    if let Some(ref r) = existing_rubric {
        or_scope.rubrics.push(r.id);
    }
    if let Some(ref a) = existing_assoc {
        or_scope.rubric_associations.push(a.id);
    }
    if !or_scope.rubrics.is_empty() || !or_scope.rubric_associations.is_empty() {
        load_or(pool, &mut perm.facts, &or_scope).await?;
    }

    // Decide whether to build a brand new rubric or update existing
    let rubric_param = call.params.value("rubric");
    // `Rubric#generate_criteria` hands `criteria_via_llm` to RubricLLMService
    // when `Rubric.ai_rubrics_enabled?(context)`
    let via_llm = rubric_param.is_some_and(|p| value_to_bool(p.get("criteria_via_llm")))
        && ct == "Course"
        && perm.course_feature_enabled(cid, "enhanced_rubrics").await?
        && perm.course_feature_enabled(cid, "ai_rubrics").await?;
    const LLM_NEEDS_ASSIGNMENT: &str = "LLM generation is only available for rubrics associated with an Assignment";
    if let (true, Some(r), Some(rparam)) = (via_llm, &existing_rubric, rubric_param) {
        // `will_change_with_update?` runs first for a found rubric: unless the
        // free-form flag changes, its `generate_criteria(params)` has no
        // association object
        let ff_changes = rparam
            .get("free_form_criterion_comments")
            .filter(|p| !matches!(p, Param::Null))
            .is_some_and(|ff| r.free_form_criterion_comments.unwrap_or(false) != (ff.text() == Some("1")));
        if !ff_changes {
            return Err(crate::after_write::page_exception(
                crate::after_write::RubyError { class: "RuntimeError", message: LLM_NEEDS_ASSIGNMENT.into() },
                crate::page::error_pages::ErrorAt::new(ct, cid, Some("rubrics")),
            ));
        }
    }
    let mut creating_new = existing_rubric.is_none();
    let mut original_rubric_id: Option<i64> = None;
    if let Some(r) = existing_rubric.clone() {
        let can_update_r = perm
            .ask(|p| {
                p.facts
                    .outcomes_rubrics
                    .rubrics
                    .get(&r.id)
                    .is_some_and(|obj| p.grants(obj, me, "update"))
            })
            .await?;
        let diff_account_ctx =
            r.context_type == "Account" && (r.context_type != ct || r.context_id != cid);
        if !can_update_r || diff_account_ctx {
            // will_change_with_update? uses params ||= {}.
            let empty = Param::Hash(Default::default());
            let rparam = rubric_param.unwrap_or(&empty);
            if will_change_with_update(pool, &r, rparam, &ctx).await? {
                // `@context.rubrics.build` with `rubric_id = original_rubric_id`
                original_rubric_id = Some(r.id);
                existing_rubric = None;
                creating_new = true;
            }
        }
    }

    let is_update = raw_rubric_id.is_some();
    let skip_points_update = call
        .params
        .get("skip_updating_points_possible")
        .is_some_and(|s| s.to_ascii_lowercase().contains("true"));
    let now = call.ctx.clock.now_naive();
    let context_code = format!("{}_{}", ct.to_ascii_lowercase(), cid);

    let can_update_target = if creating_new {
        perm.context_grants_any(&ctx, me, &["manage_assignments_edit", "manage_rubrics"])
            .await?
    } else if let Some(ref r) = existing_rubric {
        let rid = r.id;
        let r_ok = perm
            .ask(|p| {
                p.facts
                    .outcomes_rubrics
                    .rubrics
                    .get(&rid)
                    .is_some_and(|obj| p.grants(obj, me, "update"))
            })
            .await?;
        let a_ok = match existing_assoc {
            Some(ref a) => {
                let aid = a.id;
                perm.ask(|p| {
                    p.facts
                        .outcomes_rubrics
                        .rubric_associations
                        .get(&aid)
                        .is_some_and(|obj| p.grants(obj, me, "update"))
                })
                .await?
            }
            None => false,
        };
        r_ok || a_ok
    } else {
        false
    };

    let mut final_rubric: RubricFullRow;
    let mut final_assoc: Option<RubricAssociationFullRow> = existing_assoc.clone();
    let mut generated_specs: Option<Vec<CriterionSpec>> = None;

    if let (Some(rparam), true) = (rubric_param, can_update_target) {
        if creating_new && via_llm {
            // `update_with_association`: the free-form flag, then the shell's
            // `without_versioning(&:save)` with no title; under test,
            // `populate_rubric_title` names it for the course
            let ff = rparam
                .get("free_form_criterion_comments")
                .filter(|p| !matches!(p, Param::Null))
                .map(|p| p.text() == Some("1"));
            let (course_locale, course_account): (Option<String>, i64) =
                writes::course_locale_and_account(pool, cid).await.map_err(crate::api::raised::db_err)?;
            let locale = crate::api::locale::infer(
                &call.ctx,
                crate::api::locale::Context::Course(course_locale.as_deref(), course_account),
            )
            .await?;
            let test_title = crate::i18n::t(&locale, "rubric.context_name_rubric", "%{course_name} Rubric", &[("course_name", ctx.name())]);
            let deduped = deduplicate_title(pool, ct, cid, &test_title, None).await?;
            let shell = writes::insert_rubric(
                pool,
                &NewRubric {
                    user_id: Some(user_id),
                    rubric_id: original_rubric_id,
                    context_id: cid,
                    context_type: ct,
                    context_code: &context_code,
                    root_account_id,
                    title: &deduped,
                    data: None,
                    points_possible: None,
                    free_form_criterion_comments: ff,
                    hide_score_total: None,
                    hide_points: false,
                    rating_order: "descending",
                    button_display: "numeric",
                    workflow_state: "active",
                    now,
                },
            )
            .await?;
            if !call.ctx.app.test_mode {
                writes::clear_rubric_title(pool, shell.id).await.map_err(Fallback::after_write)?;
            }
            existing_rubric = Some(shell);
        } else if creating_new {
            // Insert initial shell row so we have an ID for `unique_item_id` (matches `without_versioning(&:save)`).
            let init_title = rparam
                .get("title")
                .and_then(Param::text)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{} Rubric", ctx.name()));
            let deduped = deduplicate_title(pool, ct, cid, &init_title, None).await?;
            let shell = writes::insert_rubric(
                pool,
                &NewRubric {
                    user_id: Some(user_id),
                    rubric_id: original_rubric_id,
                    context_id: cid,
                    context_type: ct,
                    context_code: &context_code,
                    root_account_id,
                    title: &deduped,
                    data: None,
                    points_possible: None,
                    free_form_criterion_comments: None,
                    hide_score_total: None,
                    hide_points: false,
                    rating_order: "descending",
                    button_display: "numeric",
                    workflow_state: "active",
                    now,
                },
            )
            .await?;
            existing_rubric = Some(shell);
        }
        if via_llm {
            // `RubricLLMService#generate_criteria_via_llm`, after a new
            // rubric's shell save; OSS `CedarClient` has no `.conversation`
            let err = if assoc_target.as_ref().and_then(AssocTarget::assignment).is_some() {
                crate::after_write::RubyError {
                    class: "NoMethodError",
                    message: "undefined method 'conversation' for class CedarClient".into(),
                }
            } else {
                crate::after_write::RubyError { class: "RuntimeError", message: LLM_NEEDS_ASSIGNMENT.into() }
            };
            return Err(crate::after_write::page_exception(err, crate::page::error_pages::ErrorAt::new(ct, cid, Some("rubrics"))));
        }
        let cur = existing_rubric.as_ref().unwrap();
        let (saved, criteria, outcome_ids) = match save_criteria(&call, &ctx, cur, rparam, ra_param, Some(user_id), creating_new)
            .await
            .map_err(Fallback::after_write)?
        {
            Ok(saved) => saved,
            Err(errs) => return Ok(call.json(json!({ "error": true, "messages": errs }))),
        };
        final_rubric = saved;

        // Generate/update RubricAssociation if association_object or url present
        let assoc_url = ra_param
            .and_then(|p| p.get("url"))
            .and_then(Param::text)
            .map(str::to_string);
        if assoc_target.is_some() || assoc_url.is_some() {
            let Some(ref target) = assoc_target else {
                return Err(crate::after_write::page_exception(
                    crate::after_write::RubyError {
                        class: "RuntimeError",
                        message: "association required".into(),
                    },
                    crate::page::error_pages::ErrorAt::new(ct, cid, Some("rubrics")),
                ));
            };
            let (atype, aid) = target.pair();
            let mut purpose = ra_param
                .and_then(|p| p.get("purpose"))
                .and_then(Param::text)
                .filter(|s| !s.is_empty())
                .unwrap_or("unknown")
                .to_string();
            let mut hide_pts = opt_param_bool(ra_param.and_then(|p| p.get("hide_points")));
            let mut use_for_grading = opt_param_bool(ra_param.and_then(|p| p.get("use_for_grading")));
            let mut hide_total = opt_param_bool(ra_param.and_then(|p| p.get("hide_score_total")));
            let hide_outcome_results =
                opt_param_bool(ra_param.and_then(|p| p.get("hide_outcome_results")));
            let bookmarked_param = opt_param_bool(ra_param.and_then(|p| p.get("bookmarked")));
            if ra_param.and_then(|p| p.get("hide_points")).and_then(Param::text) == Some("1") {
                hide_pts = Some(true);
                use_for_grading = Some(false);
                hide_total = Some(false);
            }

            // Locate existing association
            let matched = match &existing_assoc {
                Some(ea) if ea.association_type == atype && ea.association_id == aid => {
                    Some(ea.clone())
                }
                _ => {
                    if purpose == "grading" {
                        writes::find_existing_rubric_association(
                            pool,
                            final_rubric.id,
                            atype,
                            aid,
                            true,
                        )
                        .await?
                    } else if is_update {
                        writes::find_existing_rubric_association(
                            pool,
                            final_rubric.id,
                            atype,
                            aid,
                            false,
                        )
                        .await?
                    } else {
                        None
                    }
                }
            };

            if purpose == "unknown" {
                if let Some(ref m) = matched {
                    purpose = m.purpose.clone();
                }
            }

            let replaced = if purpose == "grading" {
                writes::other_grading_rubric_associations(pool, atype, aid, matched.as_ref().map(|m| m.id))
                    .await
                    .map_err(crate::api::Fallback::after_write)?
            } else {
                vec![]
            };

            let assoc_title = ra_param
                .and_then(|p| p.get("title"))
                .and_then(Param::text)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| matched.as_ref().and_then(|m| m.title.clone()))
                .or_else(|| target.title().map(str::to_string));

            let is_new_assoc = matched.is_none();
            let bookmarked = if purpose == "bookmark" {
                Some(true)
            } else {
                bookmarked_param
                    .or_else(|| matched.as_ref().and_then(|m| m.bookmarked))
                    .or(Some(true))
            };
            let final_use_for_grading = use_for_grading
                .or_else(|| matched.as_ref().and_then(|m| m.use_for_grading))
                .unwrap_or(false);
            let final_hide_points = hide_pts
                .or_else(|| matched.as_ref().and_then(|m| m.hide_points))
                .unwrap_or(false);
            let final_hide_outcome_results = hide_outcome_results
                .or_else(|| matched.as_ref().and_then(|m| m.hide_outcome_results))
                .unwrap_or(false);
            let final_hide_total =
                hide_total.or_else(|| matched.as_ref().and_then(|m| m.hide_score_total));

            let audit = SaveAudit::capture(pool, target, is_new_assoc)
                .await
                .map_err(Fallback::after_write)?;
            let saved_assoc = writes::upsert_rubric_association(
                pool,
                &UpsertRubricAssociation {
                    existing_id: matched.as_ref().map(|m| m.id),
                    rubric_id: final_rubric.id,
                    association_type: atype,
                    association_id: aid,
                    context_type: ct,
                    context_id: cid,
                    context_code: &context_code,
                    root_account_id,
                    purpose: &purpose,
                    title: assoc_title.as_deref(),
                    url: assoc_url.as_deref().or_else(|| matched.as_ref().and_then(|m| m.url.as_deref())),
                    use_for_grading: Some(final_use_for_grading),
                    hide_score_total: final_hide_total,
                    hide_points: Some(final_hide_points),
                    hide_outcome_results: Some(final_hide_outcome_results),
                    bookmarked,
                    now,
                },
            )
            .await?;
            if let Some(event) = audit {
                event.insert(pool, user_id, final_rubric.id, now).await?;
            }
            replace_other_grading_associations(&perm, pool, &replaced, final_rubric.id, now).await?;

            // Update assignment points_possible + touch + alignments + link assessment_requests
            if let Some(asgn) = target.assignment() {
                let new_pts = if final_use_for_grading && !skip_points_update {
                    final_rubric.points_possible.filter(|&p| asgn.points_possible != Some(p))
                } else {
                    None
                };
                if new_pts.is_some()
                    || matched
                        .as_ref()
                        .is_none_or(|old| old.updated_at != saved_assoc.updated_at)
                {
                    writes::update_assignment_points_and_touch(pool, asgn.id, new_pts, now)
                        .await
                        .map_err(Fallback::after_write)?;
                }
                writes::sync_content_outcome_alignments(
                    pool,
                    "Assignment",
                    asgn.id,
                    ct,
                    cid,
                    root_account_id,
                    &outcome_ids,
                    now,
                )
                .await?;
                if is_new_assoc {
                    writes::link_unlinked_assessment_requests(pool, asgn.id, saved_assoc.id, now)
                        .await?;
                }
            }

            let (acnt, ro) =
                writes::update_rubric_association_count(pool, final_rubric.id, now).await?;
            // An existing association moved onto another rubric (a clone) updates
            // the count on a different in-memory rubric; Rails renders the stale one.
            if !matched.as_ref().is_some_and(|m| m.rubric_id != final_rubric.id) {
                final_rubric.association_count = Some(acnt);
                final_rubric.read_only = Some(ro);
            }
            final_assoc = Some(saved_assoc);
        }

        generated_specs = Some(criteria);
    } else if let Some(r) = existing_rubric {
        final_rubric = r;
    } else {
        // Brand new rubric with no params[:rubric]
        let default_title = format!("{} Rubric", ctx.name());
        let deduped = deduplicate_title(pool, ct, cid, &default_title, None).await?;
        final_rubric = writes::insert_rubric(
            pool,
            &NewRubric {
                user_id: Some(user_id),
                rubric_id: None,
                context_id: cid,
                context_type: ct,
                context_code: &context_code,
                root_account_id,
                title: &deduped,
                data: None,
                points_possible: None,
                free_form_criterion_comments: None,
                hide_score_total: None,
                hide_points: false,
                rating_order: "descending",
                button_display: "numeric",
                workflow_state: "active",
                now,
            },
        )
        .await?;
    }

    // @rubric.reconcile_criteria_models(@current_user) when enhanced_rubrics is enabled
    let enhanced = match &ctx {
        ContextObj::Course(c) => perm.course_feature_enabled(c.id, "enhanced_rubrics").await?,
        ContextObj::Account(a) => perm.account_feature_enabled(a.id, "enhanced_rubrics").await?,
        ContextObj::Global => false,
    };
    if enhanced {
        if let Some(ref specs) = generated_specs {
            if !specs.is_empty() {
                let inputs: Vec<RubricCriterionInput> = specs
                    .iter()
                    .enumerate()
                    .map(|(i, c)| RubricCriterionInput {
                        order: (i + 1) as i32,
                        description: c.description.clone(),
                        long_description: c.long_description.clone(),
                        points: c.points,
                        learning_outcome_id: c.learning_outcome_id,
                        mastery_points: c.mastery_points,
                        ignore_for_scoring: c.ignore_for_scoring.unwrap_or(false),
                        criterion_use_range: c.criterion_use_range,
                    })
                    .collect();
                writes::reconcile_rubric_criteria(
                    pool,
                    final_rubric.id,
                    root_account_id,
                    user_id,
                    &inputs,
                    now,
                )
                .await?;
            }
        }
    }

    // Reload policy facts for final rubric & association to compute exact permissions
    let mut final_or_scope = OutcomesRubricsScope {
        rubrics: vec![final_rubric.id],
        ..OutcomesRubricsScope::default()
    };
    if let Some(ref a) = final_assoc {
        final_or_scope.rubric_associations.push(a.id);
    }
    load_or(pool, &mut perm.facts, &final_or_scope).await?;

    let r_perms = rubric_permissions_json(&mut perm, final_rubric.id, me).await?;
    let mut res = Map::new();
    res.insert(
        "rubric".into(),
        rubric_full_json(&final_rubric, true, Some(r_perms))?,
    );
    if let Some(ref a) = final_assoc {
        let a_perms = assoc_permissions_json(&mut perm, a.id, me).await?;
        res.insert(
            "rubric_association".into(),
            with_assessment_requests(
                pool,
                rubric_association_full_json(a, Some(a_perms), Some(skip_points_update), None, false),
                a.id,
            )
            .await?,
        );
    }
    Ok(web_or_api_json(&call, Value::Object(res), is_api))
}

// ---- RubricAssociationsController#destroy ----

pub async fn course_assoc_destroy(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| assoc_destroy(call, ScopeKind::Course, cid, id)).await
}

pub async fn account_assoc_destroy(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| assoc_destroy(call, ScopeKind::Account, aid, id)).await
}

// ---- User-context `RubricAssociationsController` & `RubricsController` writes ----
// `User` policy never grants `:manage_rubrics`, so authenticated writes against a
// valid User context return 403 Unauthorized after resolving the target record.

async fn resolve_user_ctx_id(call: &Call, raw_uid: &str) -> Result<Option<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let uid = if raw_uid == "self" {
        match call.ctx.login.as_ref() {
            Some(l) => l.user.id,
            None => return Ok(None),
        }
    } else {
        match parse_id(raw_uid) {
            Ok(id) => id,
            Err(_) => return Ok(None),
        }
    };
    if writes::user_exists_by_id(pool, uid).await? {
        Ok(Some(uid))
    } else {
        Ok(None)
    }
}

/// `RecordNotFound` after `require_context` found user `uid`.
fn user_nf(uid: i64) -> Fallback {
    Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("User", uid, None))
}

async fn user_assoc_upsert(call: Call, raw_uid: String, raw_id: Option<String>) -> Outcome {
    require_user(&call)?;
    let Some(uid) = resolve_user_ctx_id(&call, &raw_uid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let pool = call.ctx.app.db.default_pool();
    let existing = if let Some(raw) = raw_id.as_deref().filter(|s| !s.is_empty()) {
        if let Ok(aid) = parse_id(raw) {
            writes::find_rubric_association_in_context(pool, "User", uid, aid)
                .await?
                .filter(|a| a.workflow_state == "active")
        } else {
            None
        }
    } else {
        None
    };
    if existing.is_none() {
        let ra_param = call.params.value("rubric_association");
        let rid = ra_param
            .and_then(|p| p.get("rubric_id"))
            .and_then(Param::text)
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| parse_id(s).ok());
        let Some(rid) = rid else {
            return Err(user_nf(uid));
        };
        if writes::find_rubric_full(pool, rid).await?.is_none() {
            return Err(user_nf(uid));
        }
    }
    Ok(unauthorized(&call))
}

async fn user_assoc_destroy_inner(call: Call, raw_uid: String, raw_id: String) -> Outcome {
    require_user(&call)?;
    let Some(uid) = resolve_user_ctx_id(&call, &raw_uid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let Ok(aid) = parse_id(&raw_id) else {
        return Err(user_nf(uid));
    };
    let pool = call.ctx.app.db.default_pool();
    let exists = writes::find_rubric_association_in_context(pool, "User", uid, aid)
        .await?
        .is_some_and(|a| a.workflow_state == "active");
    if !exists {
        return Err(user_nf(uid));
    }
    Ok(unauthorized(&call))
}

async fn user_rubric_write(
    call: Call,
    raw_uid: String,
    raw_id: Option<String>,
    is_destroy: bool,
) -> Outcome {
    require_user(&call)?;
    let Some(uid) = resolve_user_ctx_id(&call, &raw_uid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if is_destroy {
        let Some(rid) = raw_id.as_deref().and_then(|s| parse_id(s).ok()) else {
            return Err(Fallback::nil_method("rubric"));
        };
        let pool = call.ctx.app.db.default_pool();
        if writes::find_active_assoc_for_rubric_destroy(pool, rid, "User", uid)
            .await?
            .is_none()
        {
            return Err(Fallback::nil_method("rubric"));
        }
    }
    Ok(unauthorized(&call))
}
