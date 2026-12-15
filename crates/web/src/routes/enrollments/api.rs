//! `EnrollmentsApiController`: `#index` (course, section, user), `#show`,
//! `#create` (course, section), `#destroy`, `#accept`, `#reject`, `#reactivate`,
//! `#bulk_enrollment`, `#show_temporary_enrollment_status`,
//! `#bulk_temporary_enrollment_status`.

use std::collections::{HashMap, HashSet};

use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_db::enrollments_store::{
    self as store, CourseEnrollmentVisibility, CourseRow, DefaultCourseState, EnrollmentBookmark,
    EnrollmentIndexFilter, EnrollmentKey, NewEnrollment, RoleRow, SectionRow, UserEnrollmentMode,
    UserRow,
};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::enrollment::Opts;
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, Unported};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::{
    api_find_account, api_find_course, api_find_course_section, api_find_section, api_find_term,
    api_find_user, check_english, check_english_course, local_id, random_uuid,
    unauthorized_with_no_cache,
};
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::courses::{Outcome, Perm, require_user, ruby_array, unauthorized, view};

const VALID_ENROLLMENT_TYPES: &[&str] = &[
    "StudentEnrollment",
    "TeacherEnrollment",
    "TaEnrollment",
    "ObserverEnrollment",
    "DesignerEnrollment",
];

const VALID_SELF_STATES: &[&str] = &[
    "active",
    "inactive",
    "rejected",
    "invited",
    "creation_pending",
    "pending_active",
    "pending_invited",
    "completed",
    "current_and_invited",
    "current_and_future",
    "current_future_and_restricted",
    "current_and_concluded",
];

// ---------------------------------------------------------------------------
// Bookmark pagination (`BookmarkedCollection::SimpleBookmarker` + `JSONToken`)
// ---------------------------------------------------------------------------

struct DecodedBookmark {
    kind: String,
    sortable_name: String,
    id: i64,
}

fn encode_bookmark(k: &EnrollmentKey) -> String {
    let sortable = k.sortable_name.as_deref().unwrap_or("");
    let json = serde_json::to_string(&(k.kind.as_str(), sortable, k.id)).expect("bookmark json");
    format!("bookmark:{}", URL_SAFE_NO_PAD.encode(json.as_bytes()))
}

enum ParsedPage {
    First,
    Bookmark(DecodedBookmark),
}

fn parse_bookmark_page(call: &Call) -> Result<Result<ParsedPage, Response>, Fallback> {
    let Some(raw) = call.params.get("page").filter(|s| !s.is_empty()) else {
        return Ok(Ok(ParsedPage::First));
    };
    if raw == "first" || raw == "1" {
        return Ok(Ok(ParsedPage::First));
    }
    if let Some(tok) = raw.strip_prefix("bookmark:") {
        let Ok(bytes) = URL_SAFE_NO_PAD.decode(tok.trim_end_matches('=')) else {
            return Ok(Ok(ParsedPage::First));
        };
        let Ok(Value::Array(arr)) = serde_json::from_slice::<Value>(&bytes) else {
            return Ok(Ok(ParsedPage::First));
        };
        if arr.len() == 3 {
            if let (Some(k), Some(s), Some(id)) = (arr[0].as_str(), arr[1].as_str(), arr[2].as_i64()) {
                return Ok(Ok(ParsedPage::Bookmark(DecodedBookmark {
                    kind: k.to_string(),
                    sortable_name: s.to_string(),
                    id,
                })));
            }
        }
        return Ok(Ok(ParsedPage::First));
    }
    if api::paginate::bookmark_page_invalid(raw) {
        return Ok(Err(call.error(api::paginate::invalid_page())));
    }
    Ok(Ok(ParsedPage::First))
}

fn bookmark_link_header(
    call: &Call,
    base_url: &str,
    per_page: i64,
    current_page: &str,
    next_page: Option<&str>,
) -> String {
    let mut base = format!("{base_url}?");
    let query = call.params.to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    // Folio sets `last` = `current_page` when there is no `next_page`.
    let rels: [(&str, Option<&str>); 4] = [
        ("next", next_page),
        ("last", next_page.is_none().then_some(current_page)),
        ("current", Some(current_page)),
        ("first", Some("first")),
    ];
    let mut kept = Vec::new();
    let mut size = 0;
    for (rel, page_tok) in rels {
        let Some(tok) = page_tok else { continue };
        // Rails' `Api.build_links_hash` does not percent-encode `:` in `bookmark:...`
        let link = format!("{base}page={tok}&per_page={per_page}");
        if size + link.len() > 6 * 1024 {
            break;
        }
        size += link.len();
        kept.push((rel, link));
    }
    ["current", "next", "prev", "first", "last"]
        .iter()
        .filter_map(|r| kept.iter().find(|(k, _)| k == r))
        .map(|(r, l)| format!("<{l}>; rel=\"{r}\""))
        .collect::<Vec<_>>()
        .join(",")
}

// ---------------------------------------------------------------------------
// Enrollment JSON rendering (with `:user` include support)
// ---------------------------------------------------------------------------

fn compute_temp_display_state(state: &str, state_valid_until: Option<NaiveDateTime>) -> &str {
    match state {
        "pending_active" | "pending_invited" => "future",
        "active" | "invited" => "active",
        "completed" => "completed",
        "inactive" => {
            if state_valid_until.is_some() {
                "future"
            } else {
                "inactive"
            }
        }
        other => other,
    }
}

fn encode_temp_bookmark(c: &store::TempEnrollmentCandidate) -> String {
    let fmt_dt = |dt: Option<NaiveDateTime>| -> Value {
        match dt {
            Some(d) => Value::String(d.and_utc().format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()),
            None => Value::Null,
        }
    };
    let json = serde_json::to_string(&json!([
        c.kind.as_str(),
        fmt_dt(c.start_at),
        fmt_dt(c.end_at),
        c.id
    ]))
    .expect("temp bookmark json");
    format!("bookmark:{}", URL_SAFE_NO_PAD.encode(json.as_bytes()))
}

async fn render_enrollments_json(
    call: &Call,
    enrollment_ids: &[i64],
    context_course_id: Option<i64>,
    includes: &[String],
    include_user: bool,
    grading_period_id: Option<i64>,
) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let include_group_ids = includes.iter().any(|i| i == "group_ids");
    let include_providers = includes.iter().any(|i| i == "temporary_enrollment_providers");
    let include_observed = includes.iter().any(|i| i == "observed_users");
    let manual_observed = include_observed && context_course_id.is_none();
    let mut need = Need {
        course: context_course_id,
        enrollments: enrollment_ids.to_vec(),
        observed: include_observed && context_course_id.is_some(),
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut extra_users: Vec<i64> = Vec::new();
    let mut obs_course_ids: Vec<i64> = Vec::new();
    let mut obs_user_ids: Vec<i64> = Vec::new();
    if include_providers {
        for eid in enrollment_ids {
            if let Some(pid) = rows.enrollments.get(eid).and_then(|e| e.temporary_enrollment_source_user_id) {
                if !rows.users.contains_key(&pid) && !extra_users.contains(&pid) {
                    extra_users.push(pid);
                }
            }
        }
    }
    if manual_observed {
        for eid in enrollment_ids {
            if let Some(e) = rows.enrollments.get(eid) {
                if e.kind == "ObserverEnrollment" {
                    if let Some(aid) = e.associated_user_id {
                        if !rows.users.contains_key(&aid) && !extra_users.contains(&aid) {
                            extra_users.push(aid);
                        }
                        if !obs_course_ids.contains(&e.course_id) {
                            obs_course_ids.push(e.course_id);
                        }
                        if !obs_user_ids.contains(&aid) {
                            obs_user_ids.push(aid);
                        }
                    }
                }
            }
        }
    }
    let mut obs_enr_by_cu: HashMap<(i64, i64), Vec<i64>> = HashMap::new();
    let mut extra_enr_ids: Vec<i64> = Vec::new();
    if manual_observed && !obs_course_ids.is_empty() {
        for (cid, uid, eid) in store::observed_student_enrollment_ids(pool, &obs_course_ids, &obs_user_ids).await? {
            obs_enr_by_cu.entry((cid, uid)).or_default().push(eid);
            if !need.enrollments.contains(&eid) && !extra_enr_ids.contains(&eid) {
                extra_enr_ids.push(eid);
            }
        }
    }
    if !extra_users.is_empty() || !extra_enr_ids.is_empty() {
        need.users.extend(extra_users);
        need.enrollments.extend(extra_enr_ids);
        rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    }
    let mut groups_by_user: HashMap<i64, Vec<i64>> = HashMap::new();
    if include_group_ids {
        if let Some(cid) = context_course_id {
            let all_uids: Vec<i64> = rows.users.keys().copied().collect();
            for (uid, gid) in store::course_user_group_ids(pool, cid, &all_uids).await? {
                groups_by_user.entry(uid).or_default().push(gid);
            }
        }
    }
    if let Some(gpid) = grading_period_id {
        let gp_scores = store::grading_period_scores(pool, enrollment_ids, gpid).await?;
        rows.scores = gp_scores.into_iter().map(|s| (s.enrollment_id, s)).collect();
    }
    let temp_eids: Vec<i64> = enrollment_ids
        .iter()
        .copied()
        .filter(|eid| {
            rows.enrollments
                .get(eid)
                .is_some_and(|e| e.temporary_enrollment_source_user_id.is_some())
        })
        .collect();
    let temp_states: HashMap<i64, String> = if !temp_eids.is_empty() {
        store::enrollment_states_for_display(pool, &temp_eids)
            .await?
            .into_iter()
            .map(|(eid, st, until)| (eid, compute_temp_display_state(&st, until).to_string()))
            .collect()
    } else {
        HashMap::new()
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    // Strip `group_ids` (and `observed_users` when `manual_observed`) before passing into
    // `canvas_serializers`; we populate them locally below.
    let ser_includes: Vec<String> = includes
        .iter()
        .filter(|i| {
            i.as_str() != "group_ids" && (!manual_observed || i.as_str() != "observed_users")
        })
        .cloned()
        .collect();
    let user_includes: Vec<String> = ser_includes
        .iter()
        .filter(|i| matches!(i.as_str(), "avatar_url" | "uuid" | "email"))
        .cloned()
        .collect();

    let mut fgo_flags: HashMap<i64, bool> = HashMap::new();
    let fgo_cids: Vec<i64> = rows
        .courses
        .iter()
        .filter(|(_, c)| c.settings.truthy("allow_final_grade_override"))
        .map(|(&cid, _)| cid)
        .collect();
    if !fgo_cids.is_empty() {
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let fenv = canvas_flags::Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(call.ctx.domain_root_account.id),
            local: call.ctx.app.test_mode,
        };
        for cid in fgo_cids {
            let on = if let Some(t) = canvas_flags::Target::load(
                &fenv,
                canvas_db::feature_flags::ContextRef::Course(cid),
            )
            .await?
            {
                fenv.feature_enabled(&t, "final_grades_override").await?
            } else {
                false
            };
            fgo_flags.insert(cid, on);
        }
    }

    Perm::load(call, &rows.policy_scope(me, call.ctx.domain_root_account.id))
        .await?
        .ask(|p| {
            let v = view(call, p, &rows);
            enrollment_ids
                .iter()
                .map(|&eid| {
                    let e = &rows.enrollments[&eid];
                    let opts = Opts { user: e.user_id, sis_pseudonym: None, current_period_scores: false };
                    let tstate = temp_states.get(&eid).map(String::as_str);
                    let fgo_on = Some(fgo_flags.get(&e.course_id).copied().unwrap_or(false));
                    let mut base = v.enrollment_json_ext(
                        eid,
                        &ser_includes,
                        &[],
                        &opts,
                        context_course_id,
                        tstate,
                        fgo_on,
                    )?;
                    let render_user_obj = |uid: i64, user_enrs: Option<&[i64]>| -> Result<Map<String, Value>, Unported> {
                        let mut user_obj = v.user_json(&UserArgs {
                            user: uid,
                            includes: &user_includes,
                            course: context_course_id,
                            enrollments: user_enrs,
                            excludes: &[],
                        })?;
                        if include_group_ids {
                            let gids: Vec<Value> = groups_by_user
                                .get(&uid)
                                .map(|list| list.iter().map(|&id| json!(id)).collect())
                                .unwrap_or_default();
                            user_obj.insert("group_ids".into(), Value::Array(gids));
                        }
                        // When `@context` is a `User` (`GET /api/v1/users/:user_id/enrollments`),
                        // `user_json` checks permissions on the target `User` rather than a `Course`,
                        // adding `sis_user_id`, `integration_id`, `sis_import_id`, `login_id` right
                        // after `short_name` if authorized.
                        if context_course_id.is_none() {
                            if let Some(me_id) = me {
                                // `@context` is the target user of `/api/v1/users/:user_id/enrollments` (`e.user_id`),
                                // while the serialized user / pseudonym belongs to `uid` (which may be `observed_user`).
                                let ctx_uid = e.user_id;
                                let u_policy = &p.facts.users[&UserId(ctx_uid)];
                                let domain_root = call.ctx.domain_root_account.id;
                                let ctx_logins = rows.pseudonyms.get(&ctx_uid).map_or(&[][..], Vec::as_slice);
                                let user_acct = ctx_logins
                                    .iter()
                                    .find(|l| l.workflow_state != "deleted")
                                    .map(|l| l.account_id)
                                    .unwrap_or(domain_root);
                                let user_acct_root = p.root_of(AccountId(user_acct));
                                let is_admin = p.grants(u_policy, Some(UserId(me_id)), "read_sis")
                                    || p.grants(u_policy, Some(UserId(me_id)), "view_user_logins")
                                    || !p.account_users_for(AccountId(user_acct), UserId(me_id)).is_empty()
                                    || p.grants(p.account(user_acct_root), Some(UserId(me_id)), "manage_sis");
                                if is_admin {
                                    let logins = rows.pseudonyms.get(&uid).map_or(&[][..], Vec::as_slice);
                                    let mut active_logins: Vec<_> =
                                        logins.iter().filter(|l| l.workflow_state != "deleted").collect();
                                    active_logins.sort_by_key(|l| {
                                        (l.sis_user_id.is_none(), l.unique_id.to_lowercase(), l.position)
                                    });
                                    let pseudo = active_logins
                                        .iter()
                                        .copied()
                                        .find(|l| l.account_id == domain_root)
                                        .or_else(|| active_logins.first().copied());
                                    let can_read_sis =
                                        p.grants(p.account(AccountId(domain_root)), Some(UserId(me_id)), "read_sis")
                                            || p.grants(
                                                p.account(AccountId(domain_root)),
                                                Some(UserId(me_id)),
                                                "manage_sis",
                                            );
                                    let can_manage_sis =
                                        p.grants(p.account(AccountId(domain_root)), Some(UserId(me_id)), "manage_sis");
                                    let can_view_logins =
                                        p.grants(u_policy, Some(UserId(me_id)), "view_user_logins");
                                    let mut rebuilt = Map::with_capacity(user_obj.len() + 4);
                                    for (k, val) in user_obj {
                                        let is_short = k == "short_name";
                                        rebuilt.insert(k, val);
                                        if is_short {
                                            if can_read_sis {
                                                rebuilt.insert(
                                                    "sis_user_id".into(),
                                                    pseudo.and_then(|l| l.sis_user_id.clone()).map_or(Value::Null, Into::into),
                                                );
                                                rebuilt.insert(
                                                    "integration_id".into(),
                                                    pseudo.and_then(|l| l.integration_id.clone()).map_or(Value::Null, Into::into),
                                                );
                                            }
                                            if can_manage_sis {
                                                rebuilt.insert(
                                                    "sis_import_id".into(),
                                                    pseudo.and_then(|l| l.sis_batch_id).map_or(Value::Null, Into::into),
                                                );
                                            }
                                            if can_view_logins {
                                                if let Some(l) = pseudo {
                                                    rebuilt.insert("login_id".into(), l.unique_id.clone().into());
                                                }
                                            }
                                        }
                                    }
                                    user_obj = rebuilt;
                                }
                            }
                        }
                        Ok(user_obj)
                    };
                    if manual_observed && e.kind == "ObserverEnrollment" {
                        if let Some(obs_id) = e.associated_user_id {
                            if let Some(obs_u) = rows.users.get(&obs_id) {
                                if obs_u.workflow_state != "deleted" {
                                    let obs_list = obs_enr_by_cu
                                        .get(&(e.course_id, obs_id))
                                        .map(Vec::as_slice)
                                        .unwrap_or(&[]);
                                    let obs_json = render_user_obj(obs_id, Some(obs_list))?;
                                    base.insert("observed_user".into(), Value::Object(obs_json));
                                }
                            }
                        }
                    } else if include_group_ids {
                        if let Some(Value::Object(obs_obj)) = base.get_mut("observed_user") {
                            if let Some(obs_id) = e.associated_user_id {
                                let gids: Vec<Value> = groups_by_user
                                    .get(&obs_id)
                                    .map(|list| list.iter().map(|&id| json!(id)).collect())
                                    .unwrap_or_default();
                                obs_obj.insert("group_ids".into(), Value::Array(gids));
                            }
                        }
                    }
                    if include_providers {
                        if let Some(pid) = e.temporary_enrollment_source_user_id {
                            if let Some(prov) = rows.users.get(&pid) {
                                if prov.workflow_state != "deleted" {
                                    let prov_json = render_user_obj(pid, None)?;
                                    // Insert right before `temporary_enrollment_display_state` (matching `lib/api/v1/user.rb:354`).
                                    let td = base.shift_remove("temporary_enrollment_display_state");
                                    base.insert(
                                        "temporary_enrollment_provider".into(),
                                        Value::Object(prov_json),
                                    );
                                    if let Some(td_val) = td {
                                        base.insert("temporary_enrollment_display_state".into(), td_val);
                                    }
                                }
                            }
                        }
                    }
                    if !include_user {
                        return Ok(Value::Object(base));
                    }
                    let user_obj = render_user_obj(e.user_id, None)?;
                    // Insert `"user"` right after `"html_url"` (matching `lib/api/v1/user.rb:339`).
                    let mut out = Map::with_capacity(base.len() + 1);
                    for (k, val) in base {
                        let is_html_url = k == "html_url";
                        out.insert(k, val);
                        if is_html_url {
                            out.insert("user".into(), Value::Object(user_obj.clone()));
                        }
                    }
                    Ok(Value::Object(out))
                })
                .collect::<Result<Vec<_>, Unported>>()
        })
        .await?
        .map_err(Into::into)
}

// ---------------------------------------------------------------------------
// `#index` (course, section, user)
// ---------------------------------------------------------------------------

async fn resolve_role_ids_for_index(
    call: &Call,
    account_id: i64,
    root_account_id: i64,
    raw: &crate::routes::raw_request::RawRequest,
    context: Option<(&str, i64)>,
) -> Result<Result<Option<Vec<i64>>, Response>, Fallback> {
    let params = &call.params;
    let role_ids_raw = ruby_array(params, "role_id").unwrap_or_default();
    if !role_ids_raw.is_empty() {
        let ids = role_ids_raw.iter().map(|s| api::paginate::ruby_to_i(s)).collect();
        return Ok(Ok(Some(ids)));
    }
    let role_names = ruby_array(params, "role").unwrap_or_default();
    if role_names.is_empty() {
        return Ok(Ok(None));
    }
    let pool = call.ctx.app.db.default_pool();
    let chain = store::account_chain_ids(pool, account_id).await?;
    let mut ids = Vec::with_capacity(role_names.len());
    for name in &role_names {
        let role = find_course_role_by_name(pool, root_account_id, &chain, name).await?;
        let Some(r) = role else {
            // `raise ActionController::BadRequest, "role not found"`
            return Ok(Err(raw.bad_request(call, "unknown", "role not found", context).await?));
        };
        ids.push(r.id);
    }
    Ok(Ok(Some(ids)))
}

pub(crate) async fn find_course_role_by_name(
    pool: &canvas_db::PgPool,
    root_account_id: i64,
    account_chain: &[i64],
    name: &str,
) -> Result<Option<RoleRow>, canvas_db::Error> {
    if let Some(r) = store::built_in_role(pool, name, root_account_id).await? {
        if is_course_role(&r.base_role_type) {
            return Ok(Some(r));
        }
        return Ok(None);
    }
    let mut custom = store::custom_roles_by_name(pool, name, account_chain).await?;
    if custom.is_empty() {
        return Ok(None);
    }
    // Prefer active over inactive, then lowest account in chain (`account_chain` is bottom-up).
    custom.sort_by_key(|r| {
        let inactive = if r.workflow_state == "active" { 0 } else { 1 };
        let pos = r
            .account_id
            .and_then(|aid| account_chain.iter().position(|&c| c == aid))
            .unwrap_or(usize::MAX);
        (inactive, pos, r.id)
    });
    let best = custom.remove(0);
    if is_course_role(&best.base_role_type) {
        Ok(Some(best))
    } else {
        Ok(None)
    }
}

fn is_course_role(base_role_type: &str) -> bool {
    VALID_ENROLLMENT_TYPES.contains(&base_role_type)
}

fn expand_state_param(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |s: &str| {
        if seen.insert(s.to_string()) {
            out.push(s.to_string());
        }
    };
    for s in raw {
        match s.as_str() {
            "current_and_invited" => {
                push("active");
                push("invited");
            }
            "current_and_future" => {
                for st in ["active", "invited", "creation_pending", "pending_active", "pending_invited"] {
                    push(st);
                }
            }
            "current_and_concluded" => {
                push("active");
                push("completed");
            }
            "current_future_and_restricted" => {
                for st in [
                    "active",
                    "invited",
                    "creation_pending",
                    "pending_active",
                    "pending_invited",
                    "inactive",
                ] {
                    push(st);
                }
            }
            other => push(other),
        }
    }
    out
}

fn query_builder_sql_for_state(state: &str) -> Option<&'static str> {
    match state {
        "active" => Some(
            "e.workflow_state='active' AND (c.workflow_state='available' OR c.workflow_state IN ('created', 'claimed') AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment'))",
        ),
        "invited" => Some(
            "e.workflow_state='invited' AND (c.workflow_state='available' OR c.workflow_state<>'deleted' AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment'))",
        ),
        "deleted" => Some("e.workflow_state = 'deleted'"),
        "rejected" => Some("e.workflow_state = 'rejected'"),
        "completed" => Some("e.workflow_state = 'completed'"),
        "creation_pending" => Some("e.workflow_state = 'creation_pending'"),
        "inactive" => Some("e.workflow_state = 'inactive'"),
        "current_and_invited" => Some(
            "e.workflow_state='active' AND (c.workflow_state='available' OR c.workflow_state IN ('created', 'claimed') AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')) OR e.workflow_state='invited' AND (c.workflow_state='available' OR c.workflow_state<>'deleted' AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment'))",
        ),
        "current_and_future" => Some(
            "e.workflow_state='active' AND c.workflow_state<>'deleted' OR e.workflow_state='invited' AND (c.workflow_state='available' OR c.workflow_state<>'deleted' AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment'))",
        ),
        "current_and_concluded" => Some(
            "e.workflow_state='active' AND (c.workflow_state='available' OR c.workflow_state IN ('created', 'claimed') AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')) OR e.workflow_state = 'completed'",
        ),
        _ => None,
    }
}

fn state_param_shape_ok(call: &Call) -> bool {
    match call.params.value("state") {
        None | Some(Param::Str(_)) => true,
        Some(Param::List(items)) => items.iter().all(|it| matches!(it, Param::Str(_))),
        Some(_) => false,
    }
}

async fn check_state_param_shape(
    call: &Call,
    raw: &crate::routes::raw_request::RawRequest,
    context: Option<(&str, i64)>,
) -> Result<Result<Option<Vec<String>>, Response>, Fallback> {
    match call.params.value("state") {
        None => Ok(Ok(None)),
        Some(Param::Str(s)) => Ok(Ok(Some(vec![s.clone()]))),
        Some(Param::List(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                match it {
                    Param::Str(s) => out.push(s.clone()),
                    _ => {
                        return Ok(Err(raw
                            .bad_request(call, "unknown", "state must be a single string, or an array of strings", context)
                            .await?));
                    }
                }
            }
            if out.is_empty() { Ok(Ok(None)) } else { Ok(Ok(Some(out))) }
        }
        Some(_) => Ok(Err(raw
            .bad_request(call, "unknown", "state must be a single string, or an array of strings", context)
            .await?)),
    }
}

/// `use_bookmarking?`: false when the token's developer key is in the
/// `pagination_override_key_list` setting (numeric pagination instead).
async fn uses_numeric_pagination(call: &Call) -> Result<bool, Fallback> {
    let Some(dev_key_id) = call.ctx.login.as_ref().and_then(|l| match &l.source {
        crate::auth::Source::Token(t) => Some(t.developer_key_id),
        _ => None,
    }) else {
        return Ok(false);
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(v) = canvas_db::settings::get(pool, "pagination_override_key_list").await? else {
        return Ok(false);
    };
    let shard = canvas_db::default_shard_id(pool).await?;
    let global_dk = shard * canvas_core::id::IDS_PER_SHARD + dev_key_id;
    // `split(",").map(&:to_i).include?(@access_token&.global_developer_key_id)`
    Ok(v.split(',').any(|s| api::paginate::ruby_to_i(s) == global_dk))
}

/// The developer-key override uses ordinary numbered pages, including
/// when the course or section index is filtered by a user.
async fn numeric_page(
    call: &Call,
    base_url: &str,
    ids: &[i64],
    course_id: Option<i64>,
    grading_period_id: Option<i64>,
) -> Outcome {
    let Some(page) = api::paginate::Page::from_params(&call.params, ids.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let link = page.link_header(base_url, &call.params);
    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let body = render_enrollments_json(call, page.slice(ids), course_id, &includes, true, grading_period_id).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

async fn resolve_grading_period_for_course(
    call: &Call,
    pool: &canvas_db::PgPool,
    course: &CourseRow,
) -> Result<Result<Option<i64>, Response>, Fallback> {
    let Some(raw) = call.params.get("grading_period_id").filter(|s| !s.is_empty()) else {
        return Ok(Ok(None));
    };
    let Ok(gpid) = raw.parse::<i64>() else {
        return Ok(Err(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"error": "invalid grading_period_id"}),
        ))));
    };
    if store::grading_period_valid_for_course(pool, course.id, course.enrollment_term_id, gpid)
        .await?
    {
        Ok(Ok(Some(gpid)))
    } else {
        Ok(Err(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"error": "invalid grading_period_id"}),
        ))))
    }
}

async fn resolve_grading_period_for_user(
    call: &Call,
    pool: &canvas_db::PgPool,
    user_id: i64,
) -> Result<Result<Option<i64>, Response>, Fallback> {
    let Some(raw) = call.params.get("grading_period_id").filter(|s| !s.is_empty()) else {
        return Ok(Ok(None));
    };
    let Ok(gpid) = raw.parse::<i64>() else {
        return Ok(Err(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"error": "invalid grading_period_id"}),
        ))));
    };
    if store::grading_period_valid_for_user(pool, user_id, gpid).await? {
        Ok(Ok(Some(gpid)))
    } else {
        Ok(Err(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"error": "invalid grading_period_id"}),
        ))))
    }
}

/// `GET /api/v1/courses/:course_id/enrollments(.json)` and
/// `GET /api/v1/sections/:id/enrollments(.json)`.
pub async fn course_or_section_index(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    lang: Option<String>,
    raw: crate::routes::raw_request::RawRequest,
) -> Outcome {
    // a locale settled before the browser source (`api::locale`): the
    // enrollments JSON has no translated text, but its errors do
    let pool = call.ctx.app.db.default_pool();
    let peek = match (raw_section.as_deref(), raw_course.as_deref()) {
        (Some(rs), _) => match api_find_section(&call, rs).await? {
            Ok(sec) => store::course_by_id(pool, sec.course_id).await?,
            Err(_) => None,
        },
        (None, Some(rc)) => api_find_course(&call, rc).await?.ok(),
        (None, None) => None,
    };
    // an unknown `role_id` / `role` or malformed `state` writes an ErrorReport
    // before its 400: keep the English checks there, so nothing falls back after a write
    let locale = if ["role_id", "role"].iter().all(|k| ruby_array(&call.params, k).is_none_or(|r| r.is_empty()))
        && state_param_shape_ok(&call)
    {
        crate::api::locale::settled_locale(&call, peek.as_ref().map(|c| (c.locale.as_deref(), c.account_id))).await?
    } else {
        None
    };
    let settled = locale.is_some();
    let res = course_or_section_index_in(call, raw_course, raw_section, lang, settled, raw).await?;
    crate::api::locale::localized(res, locale.as_deref()).await
}

async fn course_or_section_index_in(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    lang: Option<String>,
    settled: bool,
    raw: crate::routes::raw_request::RawRequest,
) -> Outcome {
    if !settled {
        check_english(&call, lang.as_deref()).await?;
    }
    let numeric = uses_numeric_pagination(&call).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }

    let pool = call.ctx.app.db.default_pool();
    let (course, section): (CourseRow, Option<SectionRow>) = if let Some(rs) = raw_section.as_deref() {
        let sec = match api_find_section(&call, rs).await? {
            Ok(s) => s,
            Err(res) => return Ok(res),
        };
        let Some(c) = store::course_by_id(pool, sec.course_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if c.workflow_state == "deleted" {
            return Ok(call.error(ApiError::NotFound));
        }
        (c, Some(sec))
    } else {
        let rc = raw_course.as_deref().unwrap_or("");
        let c = match api_find_course(&call, rc).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        (c, None)
    };
    if !settled {
        check_english_course(&call, &course).await?;
    }

    let base_url = if let Some(ref sec) = section {
        format!("{}/api/v1/sections/{}/enrollments", call.origin, sec.id)
    } else {
        format!("{}/api/v1/courses/{}/enrollments", call.origin, course.id)
    };

    // If `user_id` is passed on course/section enrollments, Rails delegates to `user_index_enrollments(course: @context)`.
    if let Some(uid_param) = call.params.get("user_id").filter(|s| !s.is_empty()).map(str::to_string) {
        return run_user_index(&call, &uid_param, Some(&course), section.as_ref(), &base_url, &raw, numeric).await;
    }

    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let (can_roster, can_admin_vis, can_read_as_admin, can_sis) = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, Some(UserId(me)), r);
            (
                can("read_roster") || can("view_all_grades") || can("manage_grades"),
                ["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]
                    .iter()
                    .any(|r| can(r)),
                can("read_as_admin"),
                can("read_sis") || can("manage_sis"),
            )
        })
        .await?;

    let is_observer_fallback = if !can_roster {
        store::user_has_been_observer(pool, course.id, me).await?
    } else {
        false
    };
    if !can_roster && !is_observer_fallback {
        return Ok(unauthorized(&call));
    }

    // Check SIS filter permissions
    let has_sis_filter = ["sis_account_id", "sis_course_id", "sis_section_id", "sis_user_id"]
        .iter()
        .any(|k| call.params.has(k));
    if has_sis_filter && !can_sis {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"message": "Insufficient permissions to filter by SIS fields"}),
        )));
    }
    let role_ids = match resolve_role_ids_for_index(&call, course.account_id, course.root_account_id, &raw, Some(("Course", course.id))).await? {
        Ok(r) => r,
        Err(res) => return Ok(res),
    };
    let types = ruby_array(&call.params, "type").filter(|v| !v.is_empty());
    let states = match check_state_param_shape(&call, &raw, Some(("Course", course.id))).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };

    let (sis_pseudonym_ids, sis_user_ids_resolved, sis_section_ids, sis_account_course_ids, sis_course_ids) =
        resolve_sis_filters(&call, pool).await?;
    let grading_period_id = match resolve_grading_period_for_course(&call, pool, &course).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };

    let mut vis_rows = canvas_db::serializer_rows::visibilities(pool, course.id, me).await?;
    vis_rows.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let limited_to_sections = !vis_rows.is_empty() && vis_rows.iter().all(|v| v.1);
    let can_see_student_view = (!limited_to_sections && can_admin_vis)
        || vis_rows.iter().any(|v| {
            matches!(
                v.2.as_str(),
                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment" | "StudentViewEnrollment"
            )
        });
    let vis_sections: Vec<i64> = vis_rows.iter().map(|v| v.0).collect();
    let vis_restricted_users: Vec<i64> = vis_rows.iter().filter_map(|v| v.3).chain([me]).collect();
    let obs_students = if is_observer_fallback {
        store::observed_student_ids(pool, course.id, me).await?
    } else {
        vec![]
    };

    let vis = if is_observer_fallback {
        CourseEnrollmentVisibility::Observer { observer_id: me, observed_student_ids: &obs_students }
    } else if !can_roster && !can_admin_vis {
        CourseEnrollmentVisibility::Restricted { user_ids: &vis_restricted_users, can_see_student_view }
    } else if limited_to_sections {
        CourseEnrollmentVisibility::Sections { section_ids: &vis_sections, can_see_student_view }
    } else {
        CourseEnrollmentVisibility::All { can_see_student_view }
    };

    let default_state = if states.is_some() || is_observer_fallback {
        DefaultCourseState::Explicit
    } else if can_read_as_admin {
        DefaultCourseState::AllActiveOrPending
    } else {
        DefaultCourseState::ActiveOrPending
    };

    let parsed_page = if numeric {
        ParsedPage::First
    } else {
        match parse_bookmark_page(&call)? {
            Ok(p) => p,
            Err(res) => return Ok(res),
        }
    };
    let per_page = call
        .params
        .get("per_page")
        .map_or(api::paginate::PER_PAGE, api::paginate::ruby_to_i)
        .clamp(1, api::paginate::MAX_PER_PAGE);

    let bm = match &parsed_page {
        ParsedPage::First => None,
        ParsedPage::Bookmark(b) => Some(EnrollmentBookmark {
            kind: &b.kind,
            sortable_name: &b.sortable_name,
            id: b.id,
        }),
    };

    let filter = EnrollmentIndexFilter {
        role_ids: role_ids.as_deref(),
        types: types.as_deref(),
        workflow_states: states.as_deref(),
        section_id: section.as_ref().map(|s| s.id),
        sis_pseudonym_ids: sis_pseudonym_ids.as_deref(),
        sis_user_ids_resolved: sis_user_ids_resolved.as_deref(),
        sis_section_ids: sis_section_ids.as_deref(),
        sis_account_course_ids: sis_account_course_ids.as_deref(),
        sis_course_ids: sis_course_ids.as_deref(),
        enrollment_term_id: None,
    };

    if numeric {
        // `enrollments.order(:type, User.sortable_name_order_by_clause("users"), :id)`
        // through `Api.paginate`: the bookmark query's order, sliced by page
        let all = store::query_course_enrollments(pool, course.id, &vis, default_state, &filter, None, i64::MAX)
            .await?;
        let ids: Vec<_> = all.iter().map(|k| k.id).collect();
        return numeric_page(&call, &base_url, &ids, Some(course.id), grading_period_id).await;
    }

    let mut keys = store::query_course_enrollments(
        pool,
        course.id,
        &vis,
        default_state,
        &filter,
        bm.as_ref(),
        per_page + 1,
    )
    .await?;

    let has_more = keys.len() as i64 > per_page;
    if has_more {
        keys.truncate(per_page as usize);
    }

    let current_tok = match &parsed_page {
        ParsedPage::First => "first".to_string(),
        ParsedPage::Bookmark(_) => call.params.get("page").unwrap_or("first").to_string(),
    };
    let next_tok = if has_more { keys.last().map(encode_bookmark) } else { None };
    let link = bookmark_link_header(&call, &base_url, per_page, &current_tok, next_tok.as_deref());

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let eids: Vec<i64> = keys.iter().map(|k| k.id).collect();
    let body = render_enrollments_json(&call, &eids, Some(course.id), &includes, true, grading_period_id).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

/// `GET /api/v1/users/:user_id/enrollments(.json)`.
pub async fn user_index(
    call: Call,
    raw_user: String,
    lang: Option<String>,
    raw: crate::routes::raw_request::RawRequest,
) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    let numeric = uses_numeric_pagination(&call).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let base_url = format!("{}/api/v1/users/{}/enrollments", call.origin, raw_user);
    run_user_index(&call, &raw_user, None, None, &base_url, &raw, numeric).await
}

async fn run_user_index(
    call: &Call,
    raw_user: &str,
    course: Option<&CourseRow>,
    section: Option<&SectionRow>,
    base_url: &str,
    raw: &crate::routes::raw_request::RawRequest,
    numeric: bool,
) -> Outcome {
    let target_user = match api_find_user(call, raw_user).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let err_ctx = match course {
        Some(c) => Some(("Course", c.id)),
        None => Some(("User", target_user.id)),
    };

    let is_self = target_user.id == me;
    let states = match check_state_param_shape(call, raw, err_ctx).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };

    // Temporary enrollment index filters (`temporary_enrollments_for_recipient` /
    // `temporary_enrollment_recipients_for_provider`) when feature flag is enabled.
    let has_temp_param = call.params.has("temporary_enrollments_for_recipient")
        || call.params.has("temporary_enrollment_recipients_for_provider");
    if has_temp_param {
        let flag_scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(domain_root)],
            ..Default::default()
        };
        let temp_enabled = Perm::load(call, &flag_scope)
            .await?
            .ask(|p| p.feature_enabled(AccountId(domain_root), "temporary_enrollments"))
            .await?;
        if temp_enabled {
            let as_recipient = call.params.boolean("temporary_enrollments_for_recipient");
            let as_provider = call.params.boolean("temporary_enrollment_recipients_for_provider");
            let per_page = call
                .params
                .get("per_page")
                .map_or(api::paginate::PER_PAGE, api::paginate::ruby_to_i)
                .clamp(1, api::paginate::MAX_PER_PAGE);
            if !as_recipient && !as_provider {
                if numeric {
                    return numeric_page(call, base_url, &[], course.map(|c| c.id), None).await;
                }
                let link = bookmark_link_header(call, base_url, per_page, "first", None);
                return Ok(api::with_link(call.json(Value::Array(vec![])), &link));
            }
            let grading_period_id = match course {
                Some(c) => match resolve_grading_period_for_course(call, pool, c).await? {
                    Ok(g) => g,
                    Err(res) => return Ok(res),
                },
                None => match resolve_grading_period_for_user(call, pool, target_user.id).await? {
                    Ok(g) => g,
                    Err(res) => return Ok(res),
                },
            };
            let expanded = states.as_deref().map(expand_state_param);
            let (role_account, role_root) = match course {
                Some(c) => (c.account_id, c.root_account_id),
                None => (domain_root, domain_root),
            };
            let role_ids = match resolve_role_ids_for_index(call, role_account, role_root, raw, err_ctx).await? {
                Ok(r) => r,
                Err(res) => return Ok(res),
            };
            let types = ruby_array(&call.params, "type").filter(|v| !v.is_empty());
            let (sis_pseudonym_ids, sis_user_ids_resolved, sis_section_ids, sis_account_course_ids, sis_course_ids) =
                resolve_sis_filters(call, pool).await?;
            let enrollment_term_id =
                if let Some(raw_term) = call.params.get("enrollment_term_id").filter(|s| !s.is_empty()) {
                    match api_find_term(call, domain_root, raw_term).await? {
                        Ok(t) if t.workflow_state != "deleted" => Some(t.id),
                        Ok(_) => return Ok(call.error(ApiError::NotFound)),
                        Err(res) => return Ok(res),
                    }
                } else {
                    None
                };
            let filter = EnrollmentIndexFilter {
                role_ids: role_ids.as_deref(),
                types: types.as_deref(),
                workflow_states: None,
                section_id: section.map(|s| s.id),
                sis_pseudonym_ids: sis_pseudonym_ids.as_deref(),
                sis_user_ids_resolved: sis_user_ids_resolved.as_deref(),
                sis_section_ids: sis_section_ids.as_deref(),
                sis_account_course_ids: sis_account_course_ids.as_deref(),
                sis_course_ids: sis_course_ids.as_deref(),
                enrollment_term_id,
            };
            let candidates = store::query_temporary_enrollments(
                pool,
                target_user.id,
                as_recipient,
                expanded.as_deref(),
                &filter,
                numeric,
            )
            .await?;
            if candidates.is_empty() {
                if numeric {
                    return numeric_page(call, base_url, &[], course.map(|c| c.id), None).await;
                }
                let link = bookmark_link_header(call, base_url, per_page, "first", None);
                return Ok(api::with_link(call.json(Value::Array(vec![])), &link));
            }
            let acct_ids: Vec<AccountId> = candidates
                .iter()
                .map(|c| AccountId(c.course_account_id))
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            let perm_scope = GroupScope {
                users: vec![UserId(me)],
                accounts: acct_ids,
                ..Default::default()
            };
            let allowed_accounts: HashSet<i64> = Perm::load(call, &perm_scope)
                .await?
                .ask(|p| {
                    candidates
                        .iter()
                        .map(|c| c.course_account_id)
                        .filter(|&aid| {
                            let a = p.account(AccountId(aid));
                            p.grants(a, Some(UserId(me)), "temporary_enrollments_add")
                                || p.grants(a, Some(UserId(me)), "temporary_enrollments_edit")
                                || p.grants(a, Some(UserId(me)), "temporary_enrollments_delete")
                        })
                        .collect()
                })
                .await?;
            let authorized: Vec<_> = candidates
                .into_iter()
                .filter(|c| allowed_accounts.contains(&c.course_account_id))
                .collect();
            if authorized.is_empty() {
                return Ok(unauthorized(call));
            }
            if numeric {
                let ids: Vec<_> = authorized.iter().map(|row| row.id).collect();
                return numeric_page(call, base_url, &ids, course.map(|c| c.id), grading_period_id).await;
            }
            let (start_idx, current_tok) = match call.params.get("page").filter(|s| !s.is_empty()) {
                None | Some("first") | Some("1") => (0usize, "first".to_string()),
                Some(raw) if raw.starts_with("bookmark:") => {
                    let tok = &raw["bookmark:".len()..];
                    // The anchor can have disappeared since the prior
                    // page. Compare its full key, with SQL ASC NULLS LAST.
                    type Key = (String, Option<String>, Option<String>, i64);
                    let key = URL_SAFE_NO_PAD.decode(tok.trim_end_matches('=')).ok()
                        .and_then(|b| serde_json::from_slice::<Key>(&b).ok())
                        .and_then(|(kind, start, end, id)| {
                            let parse = |date: String| chrono::DateTime::parse_from_rfc3339(&date).map(|d| d.naive_utc());
                            Some((kind, start.map(parse).transpose().ok()?, end.map(parse).transpose().ok()?, id))
                        });
                    if let Some((kind, start, end, id)) = key {
                        let nullable = |d: Option<NaiveDateTime>| (d.is_none(), d);
                        let anchor = (kind.as_str(), nullable(start), nullable(end), id);
                        let idx = authorized.partition_point(|row| {
                            (row.kind.as_str(), nullable(row.start_at), nullable(row.end_at), row.id) <= anchor
                        });
                        (idx, raw.to_owned())
                    } else {
                        (0, "first".to_owned())
                    }
                }
                Some(raw) if api::paginate::bookmark_page_invalid(raw) => {
                    return Ok(call.error(api::paginate::invalid_page()));
                }
                Some(_) => (0usize, "first".to_string()),
            };
            let rem = &authorized[start_idx..];
            let take = rem.len().min(per_page as usize);
            let page_items = &rem[..take];
            let has_more = rem.len() > take;
            let next_tok = if has_more {
                page_items.last().map(encode_temp_bookmark)
            } else {
                None
            };
            let link = bookmark_link_header(call, base_url, per_page, &current_tok, next_tok.as_deref());
            let includes = ruby_array(&call.params, "include").unwrap_or_default();
            let eids: Vec<i64> = page_items.iter().map(|c| c.id).collect();
            let body = render_enrollments_json(call, &eids, course.map(|c| c.id), &includes, true, grading_period_id).await?;
            return Ok(api::with_link(call.json(Value::Array(body)), &link));
        }
    }

    let approved_root_accounts;
    let expanded_states;

    let mode = if is_self {
        if let Some(ref st_list) = states {
            for s in st_list {
                if !VALID_SELF_STATES.contains(&s.as_str()) {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({"error": format!("Invalid state {s}")}),
                    )));
                }
            }
            let qb_parts: Vec<&str> = st_list.iter().filter_map(|s| query_builder_sql_for_state(s)).collect();
            let qb_sql = qb_parts.join(" OR ");
            expanded_states = expand_state_param(st_list);
            UserEnrollmentMode::SelfWithStates { qb_sql, expanded_states: &expanded_states }
        } else {
            UserEnrollmentMode::SelfDefault
        }
    } else if let Some(c) = course {
        let scope = GroupScope {
            users: vec![UserId(me)],
            courses: vec![CourseId(c.id)],
            ..Default::default()
        };
        let can_course = Perm::load(call, &scope)
            .await?
            .ask(|p| {
                let cr = &p.facts.courses[&CourseId(c.id)];
                p.grants(cr, Some(UserId(me)), "read_roster")
                    || p.grants(cr, Some(UserId(me)), "view_all_grades")
                    || p.grants(cr, Some(UserId(me)), "manage_grades")
            })
            .await?;
        let has_obs = if !can_course {
            store::user_has_been_observer(pool, c.id, me).await?
        } else {
            false
        };
        if !can_course && !has_obs {
            return Ok(unauthorized(call));
        }
        UserEnrollmentMode::OtherInCourse {
            course_id: c.id,
            default_active_or_invited: states.is_none(),
        }
    } else {
        let roots = store::user_associated_root_account_ids(pool, target_user.id).await?;
        let mut accounts_scope: Vec<AccountId> = roots.iter().map(|&id| AccountId(id)).collect();
        accounts_scope.push(AccountId(domain_root));
        let scope = GroupScope {
            users: vec![UserId(me), UserId(target_user.id)],
            accounts: accounts_scope,
            ..Default::default()
        };
        let (domain_can_roster, approved) = Perm::load(call, &scope)
            .await?
            .ask(|p| {
                let is_parent = p.grants(&p.facts.users[&UserId(target_user.id)], Some(UserId(me)), "read_as_parent");
                let approved: Vec<i64> = roots
                    .iter()
                    .copied()
                    .filter(|&ra| is_parent || p.grants(p.account(AccountId(ra)), Some(UserId(me)), "read_roster"))
                    .collect();
                let dom = p.grants(p.account(AccountId(domain_root)), Some(UserId(me)), "read_roster");
                (dom, approved)
            })
            .await?;
        if !domain_can_roster && approved.is_empty() {
            return Ok(unauthorized(call));
        }
        approved_root_accounts = approved;
        UserEnrollmentMode::OtherAcrossAccounts {
            approved_root_accounts: &approved_root_accounts,
            default_active_or_invited: states.is_none(),
        }
    };

    // Check SIS filter permissions
    let has_sis_filter = ["sis_account_id", "sis_course_id", "sis_section_id", "sis_user_id"]
        .iter()
        .any(|k| call.params.has(k));
    if has_sis_filter {
        let can_sis = if let Some(c) = course {
            let scope = GroupScope { users: vec![UserId(me)], courses: vec![CourseId(c.id)], ..Default::default() };
            Perm::load(call, &scope)
                .await?
                .ask(|p| {
                    let cr = &p.facts.courses[&CourseId(c.id)];
                    p.grants(cr, Some(UserId(me)), "read_sis") || p.grants(cr, Some(UserId(me)), "manage_sis")
                })
                .await?
        } else {
            let scope = GroupScope {
                users: vec![UserId(me)],
                accounts: vec![AccountId(domain_root)],
                ..Default::default()
            };
            Perm::load(call, &scope)
                .await?
                .ask(|p| {
                    let a = p.account(AccountId(domain_root));
                    p.grants(a, Some(UserId(me)), "read_sis") || p.grants(a, Some(UserId(me)), "manage_sis")
                })
                .await?
        };
        if !can_sis {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"message": "Insufficient permissions to filter by SIS fields"}),
            )));
        }
    }
    let enrollment_term_id = if let Some(raw_term) = call.params.get("enrollment_term_id").filter(|s| !s.is_empty()) {
        match api_find_term(call, domain_root, raw_term).await? {
            Ok(t) if t.workflow_state != "deleted" => Some(t.id),
            Ok(_) => return Ok(call.error(ApiError::NotFound)),
            Err(res) => return Ok(res),
        }
    } else {
        None
    };

    let (role_account, role_root) = match course {
        Some(c) => (c.account_id, c.root_account_id),
        None => (domain_root, domain_root),
    };
    let role_ids = match resolve_role_ids_for_index(call, role_account, role_root, raw, err_ctx).await? {
        Ok(r) => r,
        Err(res) => return Ok(res),
    };
    let types = ruby_array(&call.params, "type").filter(|v| !v.is_empty());
    let (sis_pseudonym_ids, sis_user_ids_resolved, sis_section_ids, sis_account_course_ids, sis_course_ids) =
        resolve_sis_filters(call, pool).await?;
    let grading_period_id = match course {
        Some(c) => match resolve_grading_period_for_course(call, pool, c).await? {
            Ok(g) => g,
            Err(res) => return Ok(res),
        },
        None => match resolve_grading_period_for_user(call, pool, target_user.id).await? {
            Ok(g) => g,
            Err(res) => return Ok(res),
        },
    };

    let parsed_page = if numeric {
        ParsedPage::First
    } else {
        match parse_bookmark_page(call)? {
            Ok(p) => p,
            Err(res) => return Ok(res),
        }
    };
    let per_page = call
        .params
        .get("per_page")
        .map_or(api::paginate::PER_PAGE, api::paginate::ruby_to_i)
        .clamp(1, api::paginate::MAX_PER_PAGE);
    let bm = match &parsed_page {
        ParsedPage::First => None,
        ParsedPage::Bookmark(b) => Some(EnrollmentBookmark {
            kind: &b.kind,
            sortable_name: &b.sortable_name,
            id: b.id,
        }),
    };

    let filter = EnrollmentIndexFilter {
        role_ids: role_ids.as_deref(),
        types: types.as_deref(),
        workflow_states: states.as_deref(),
        section_id: section.map(|s| s.id),
        sis_pseudonym_ids: sis_pseudonym_ids.as_deref(),
        sis_user_ids_resolved: sis_user_ids_resolved.as_deref(),
        sis_section_ids: sis_section_ids.as_deref(),
        sis_account_course_ids: sis_account_course_ids.as_deref(),
        sis_course_ids: sis_course_ids.as_deref(),
        enrollment_term_id,
    };

    let mut keys = store::query_user_enrollments(
        pool,
        target_user.id,
        course.map(|c| c.id),
        &mode,
        &filter,
        bm.as_ref(),
        if numeric { i64::MAX } else { per_page + 1 },
    )
    .await?;

    if numeric {
        let ids: Vec<_> = keys.iter().map(|k| k.id).collect();
        return numeric_page(call, base_url, &ids, course.map(|c| c.id), grading_period_id).await;
    }
    let has_more = keys.len() as i64 > per_page;
    if has_more {
        keys.truncate(per_page as usize);
    }

    let current_tok = match &parsed_page {
        ParsedPage::First => "first".to_string(),
        ParsedPage::Bookmark(_) => call.params.get("page").unwrap_or("first").to_string(),
    };
    let next_tok = if has_more { keys.last().map(encode_bookmark) } else { None };
    let link = bookmark_link_header(call, base_url, per_page, &current_tok, next_tok.as_deref());

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let eids: Vec<i64> = keys.iter().map(|k| k.id).collect();
    let body = render_enrollments_json(call, &eids, course.map(|c| c.id), &includes, true, grading_period_id).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

async fn resolve_sis_filters(
    call: &Call,
    pool: &canvas_db::PgPool,
) -> Result<(Option<Vec<i64>>, Option<Vec<i64>>, Option<Vec<i64>>, Option<Vec<i64>>, Option<Vec<i64>>), Fallback> {
    let root = call.ctx.domain_root_account.id;
    let (sis_pseudonym_ids, sis_user_ids_resolved) =
        if let Some(list) = ruby_array(&call.params, "sis_user_id").filter(|l| !l.is_empty()) {
            if call.params.boolean("created_for_sis_id") {
                (Some(store::pseudonym_ids_by_sis_user(pool, root, &list).await?), None)
            } else {
                (None, Some(store::user_ids_by_sis_user(pool, root, &list).await?))
            }
        } else {
            (None, None)
        };
    let sis_section_ids = if let Some(list) = ruby_array(&call.params, "sis_section_id").filter(|l| !l.is_empty()) {
        Some(store::section_ids_by_sis(pool, root, &list).await?)
    } else {
        None
    };
    let sis_account_course_ids =
        if let Some(list) = ruby_array(&call.params, "sis_account_id").filter(|l| !l.is_empty()) {
            Some(store::course_ids_by_sis_account(pool, root, &list).await?)
        } else {
            None
        };
    let sis_course_ids = if let Some(list) = ruby_array(&call.params, "sis_course_id").filter(|l| !l.is_empty()) {
        Some(store::course_ids_by_sis_course(pool, root, &list).await?)
    } else {
        None
    };
    Ok((
        sis_pseudonym_ids,
        sis_user_ids_resolved,
        sis_section_ids,
        sis_account_course_ids,
        sis_course_ids,
    ))
}

// ---------------------------------------------------------------------------
// `#show` (`GET /api/v1/accounts/:account_id/enrollments/:id`)
// ---------------------------------------------------------------------------

pub async fn show(call: Call, raw_account: String, raw_id: String, lang: Option<String>) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match api_find_account(&call, &raw_account, false).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let root_id = if account.root_account_id.is_none_or(|r| r == 0) {
        account.id
    } else {
        account.root_account_id.unwrap_or(account.id)
    };
    let id = local_id(&call, crate::api::format::api_id(&raw_id)?).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(enrollment) = store::enrollment_in_root_account(pool, root_id, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    if enrollment.user_id != me {
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(account.id)],
            ..Default::default()
        };
        let allowed = Perm::load(&call, &scope)
            .await?
            .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "read_roster"))
            .await?;
        if !allowed {
            return Ok(unauthorized(&call));
        }
    }

    if account.root_account_id.is_some_and(|r| r != 0) {
        let Some(course) = store::course_by_id(pool, enrollment.course_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let chain = store::account_chain_ids(pool, course.account_id).await?;
        if !chain.contains(&account.id) {
            return Ok(call.error(ApiError::NotFound));
        }
    }

    let mut list = render_enrollments_json(&call, &[enrollment.id], None, &[], false, None).await?;
    Ok(call.json(list.remove(0)))
}

// ---------------------------------------------------------------------------
// Temporary enrollment status endpoints
// ---------------------------------------------------------------------------

/// `GET /api/v1/users/:user_id/temporary_enrollment_status(.json)`.
pub async fn show_temp_status(call: Call, raw_user: String, lang: Option<String>) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let user = match api_find_user(&call, &raw_user).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let domain_root = call.ctx.domain_root_account.id;
    let scope = GroupScope {
        users: vec![UserId(me), UserId(user.id)],
        accounts: vec![AccountId(domain_root)],
        ..Default::default()
    };
    let (enabled, allowed) = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            let en = p.feature_enabled(AccountId(domain_root), "temporary_enrollments");
            let al = en && p.grants(&p.facts.users[&UserId(user.id)], Some(UserId(me)), "api_show_user");
            (en, al)
        })
        .await?;
    if !enabled {
        // Rails reaches the end of the action with no render -> 204 No Content!
        return Ok(Response::builder().status(StatusCode::NO_CONTENT).body(axum::body::Body::empty()).unwrap());
    }
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let account_id = if let Some(ra) = call.params.get("account_id").filter(|s| !s.is_empty()) {
        match api_find_account(&call, ra, false).await? {
            Ok(a) => Some(a.id),
            Err(res) => return Ok(res),
        }
    } else {
        None
    };
    let pool = call.ctx.app.db.default_pool();
    let (providers, recipients, can_provides) =
        store::temporary_enrollment_status_sets(pool, &[user.id], account_id).await?;
    Ok(call.json(json!({
        "is_provider": providers.contains(&user.id),
        "is_recipient": recipients.contains(&user.id),
        "can_provide": can_provides.contains(&user.id),
    })))
}

/// `GET /api/v1/temporary_enrollment_status(.json)`.
pub async fn bulk_temp_status(call: Call, lang: Option<String>) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let domain_root = call.ctx.domain_root_account.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(domain_root)],
        ..Default::default()
    };
    let enabled = Perm::load(&call, &scope)
        .await?
        .ask(|p| p.feature_enabled(AccountId(domain_root), "temporary_enrollments"))
        .await?;
    if !enabled {
        return Ok(call.json(json!({})));
    }
    let raw_ids = ruby_array(&call.params, "user_ids").unwrap_or_default();
    if raw_ids.is_empty() {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({}))));
    }
    let limit = call
        .params
        .get("limit")
        .map_or(api::paginate::PER_PAGE, api::paginate::ruby_to_i)
        .min(api::paginate::MAX_PER_PAGE)
        .max(0) as usize;
    let mut seen = HashSet::new();
    let mut user_ids = Vec::new();
    for raw in &raw_ids {
        let id = api::paginate::ruby_to_i(raw);
        if seen.insert(id) {
            user_ids.push(id);
            if user_ids.len() >= limit {
                break;
            }
        }
    }
    let account_id = if let Some(ra) = call.params.get("account_id").filter(|s| !s.is_empty()) {
        match api_find_account(&call, ra, false).await? {
            Ok(a) => Some(a.id),
            Err(res) => return Ok(res),
        }
    } else {
        None
    };

    let pool = call.ctx.app.db.default_pool();
    let existing = store::users_existing(pool, &user_ids).await?;
    let mut scope_users = vec![UserId(me)];
    scope_users.extend(existing.iter().map(|&id| UserId(id)));
    let scope = GroupScope {
        users: scope_users,
        accounts: vec![AccountId(domain_root)],
        ..Default::default()
    };
    let authorized: Vec<i64> = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            existing
                .iter()
                .copied()
                .filter(|&uid| p.grants(&p.facts.users[&UserId(uid)], Some(UserId(me)), "api_show_user"))
                .collect()
        })
        .await?;

    let (providers, recipients, can_provides) =
        store::temporary_enrollment_status_sets(pool, &authorized, account_id).await?;
    let pset: HashSet<i64> = providers.into_iter().collect();
    let rset: HashSet<i64> = recipients.into_iter().collect();
    let cset: HashSet<i64> = can_provides.into_iter().collect();

    let mut out = Map::new();
    for uid in authorized {
        out.insert(
            uid.to_string(),
            json!({
                "is_provider": pset.contains(&uid),
                "is_recipient": rset.contains(&uid),
                "can_provide": cset.contains(&uid),
            }),
        );
    }
    Ok(call.json(Value::Object(out)))
}

// ---------------------------------------------------------------------------
// `#create` (`POST /api/v1/courses/:course_id/enrollments`, `POST /api/v1/sections/:id/enrollments`)
// ---------------------------------------------------------------------------

/// `start_at=`/`end_at=` with a param: the time-zone-aware attribute cast
/// in `Time.zone`.
async fn parse_opt_dt(call: &Call, param: Option<&Param>) -> Result<Option<NaiveDateTime>, Fallback> {
    match param {
        None | Some(Param::Null) => Ok(None),
        // StrongParameters drops non-scalar values.
        Some(p) => match p.text() {
            None => Ok(None),
            Some(s) => {
                let zone = crate::time_parse::request_zone(&call.ctx).await?;
                Ok(crate::time_parse::ar_cast(&zone, s, call.ctx.clock.now_naive()))
            }
        },
    }
}

pub async fn create(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    lang: Option<String>,
) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let (course, mut section): (CourseRow, Option<SectionRow>) = if let Some(rs) = raw_section.as_deref() {
        let sec = match api_find_section(&call, rs).await? {
            Ok(s) => s,
            Err(res) => return Ok(res),
        };
        let Some(c) = store::course_by_id(pool, sec.course_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if c.workflow_state == "deleted" {
            return Ok(call.error(ApiError::NotFound));
        }
        (c, Some(sec))
    } else {
        let rc = raw_course.as_deref().unwrap_or("");
        let c = match api_find_course(&call, rc).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        (c, None)
    };
    check_english_course(&call, &course).await?;

    let params = &call.params;
    let mut errors: Vec<&'static str> = Vec::new();
    let has_enrollment_hash = matches!(params.value("enrollment"), Some(Param::Hash(h)) if !h.is_empty());
    let mut resolved_type = String::new();
    let mut resolved_role: Option<RoleRow> = None;

    if !has_enrollment_hash {
        errors.push("No parameters given");
    } else {
        if params.get("enrollment[self_enrollment_code]").is_some() {
            return create_self_enrollment(&call, &course, section).await;
        }
        let mut kind = params
            .get("enrollment[type]")
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let chain = store::account_chain_ids(pool, course.account_id).await?;

        let role = if let Some(rid_raw) = params.get("enrollment[role_id]").filter(|s| !s.is_empty()) {
            let rid = rid_raw.parse::<i64>().ok();
            match rid {
                Some(id) => match store::role_by_id(pool, id).await? {
                    Some(r) if r.workflow_state == "built_in" || r.account_id.is_some_and(|a| chain.contains(&a)) => {
                        Some(r)
                    }
                    _ => None,
                },
                None => None,
            }
        } else if let Some(rname) = params.get("enrollment[role]").filter(|s| !s.is_empty()) {
            find_course_role_by_name(pool, course.root_account_id, &chain, rname).await?
        } else {
            let t = kind.get_or_insert_with(|| "StudentEnrollment".to_string());
            let r = store::built_in_role(pool, t, course.root_account_id).await?;
            if r.as_ref().is_none_or(|r| !is_course_role(&r.base_role_type)) {
                errors.push("Invalid type");
            }
            r
        };

        if let Some(r) = role.filter(|r| is_course_role(&r.base_role_type) && r.workflow_state != "deleted") {
            let t = kind.get_or_insert_with(|| r.base_role_type.clone());
            if r.workflow_state == "inactive" {
                errors.push("Cannot create an enrollment with this role because it is inactive.");
            } else if *t != r.base_role_type {
                errors.push("The specified type must match the base type for the role");
            } else {
                resolved_type = t.clone();
                resolved_role = Some(r);
            }
        } else if errors.is_empty() {
            errors.push("Invalid role");
        }

        // `@trusted_account` is never set, so a `root_account` with a SIS or
        // integration id still finds the user by `enrollment[user_id]`
        let blank = |k: &str| params.get(k).is_none_or(|s| s.trim().is_empty());
        if !blank("root_account") && blank("enrollment[sis_user_id]") && blank("enrollment[integration_id]") {
            errors.push("Can't create an enrollment without a sis_user_id or integration_id when root_account is provided");
        } else if blank("root_account") && blank("enrollment[user_id]") {
            errors.push("Can't create an enrollment without a user. Include enrollment[user_id] to create an enrollment");
        }
    }

    if !errors.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"message": errors.join(", ")}),
        )));
    }
    let role = resolved_role.expect("validated role");

    // Permission check: `can_create_enrollment_for?(@context, session, type)`
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    if course.template == Some(true) {
        return Ok(unauthorized(&call));
    }
    if matches!(resolved_type.as_str(), "StudentEnrollment" | "ObserverEnrollment")
        && store::is_master_course(pool, course.id).await?
    {
        return Ok(unauthorized(&call));
    }
    let create_perm = match resolved_type.as_str() {
        "TeacherEnrollment" => "add_teacher_to_course",
        "TaEnrollment" => "add_ta_to_course",
        "DesignerEnrollment" => "add_designer_to_course",
        "StudentEnrollment" => "add_student_to_course",
        "ObserverEnrollment" => "add_observer_to_course",
        _ => return Ok(unauthorized(&call)),
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.root_account_id)],
        ..Default::default()
    };
    let (can_create, temp_enabled) = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(c, Some(UserId(me)), create_perm),
                p.feature_enabled(AccountId(course.root_account_id), "temporary_enrollments"),
            )
        })
        .await?;
    if !can_create {
        return Ok(unauthorized(&call));
    }

    // Resolve section (if specified or from section URL)
    if section.is_none() {
        if let Some(csid) = params.get("enrollment[course_section_id]").filter(|s| !s.is_empty()) {
            section = match api_find_course_section(&call, course.id, csid).await? {
                Ok(s) => Some(s),
                Err(res) => return Ok(res),
            };
        }
    }

    // Resolve target user
    let raw_uid = params.get("enrollment[user_id]").unwrap_or("");
    let target_user: UserRow = match api_find_user(&call, raw_uid).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };

    // `user.can_be_enrolled_in_course?(@context)`
    let has_pseudo = store::user_has_pseudonym_in_account(pool, target_user.id, course.root_account_id).await?;
    let can_enroll = has_pseudo
        || (target_user.workflow_state == "creation_pending"
            && store::user_has_enrollment_in_course(pool, target_user.id, course.id).await?);
    if !can_enroll {
        return Ok(call.error(ApiError::NotFound));
    }

    // Concluded course check
    let now = call.ctx.clock.now_naive();
    let course_concluded = is_course_concluded(&course, now);
    if course_concluded {
        let allowed_move = match &section {
            Some(sec) => {
                let sec_concluded = sec.restrict_enrollments_to_section_dates == Some(true)
                    && sec.end_at.is_some_and(|e| e < now);
                let sec_open = if sec.restrict_enrollments_to_section_dates == Some(true) && sec.end_at.is_some() {
                    !sec_concluded
                } else {
                    false
                };
                sec_open && store::user_has_enrollment_in_course(pool, target_user.id, course.id).await?
            }
            None => false,
        };
        if !allowed_move {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"message": "Can't add an enrollment to a concluded course."}),
            )));
        }
    }

    // Validations matching `Enrollment` model
    let is_fake = Settings::parse(target_user.preferences.as_deref()).truthy("fake_student");
    if is_fake {
        let msg = "cannot add a student view student in a regular role";
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"errors": {"user_id": [{"attribute": "user_id", "message": msg, "type": msg}]}}),
        )));
    }
    let associated_user_id = match params.get("enrollment[associated_user_id]").filter(|s| !s.is_empty()) {
        Some(raw) => Some(local_id(&call, raw).await?),
        None => None,
    };
    if associated_user_id.is_some() && resolved_type != "ObserverEnrollment" {
        let msg = "only ObserverEnrollments may have an associated_user_id";
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"errors": {"associated_user_id": [{"attribute": "associated_user_id", "message": msg, "type": msg}]}}),
        )));
    }
    if resolved_type == "ObserverEnrollment" {
        if associated_user_id == Some(target_user.id) {
            let msg = "Cannot observe yourself";
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": {"associated_user_id": [{"attribute": "associated_user_id", "message": msg, "type": msg}]}}),
            )));
        }
        if let Some(aid) = associated_user_id {
            if store::observer_observing_self_loop(pool, course.id, target_user.id, aid).await? {
                let msg = "Cannot observe observer observing self";
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({"errors": {"associated_user_id": [{"attribute": "associated_user_id", "message": msg, "type": msg}]}}),
                )));
            }
        }
    }

    let sec = match section {
        Some(s) => s,
        None => match store::default_section(pool, course.id).await? {
            Some(s) => s,
            // write-safety: default section; Rails' rerun finds it
            None => store::create_default_section(pool, &course, now).await?,
        },
    };

    let start_at = parse_opt_dt(&call, params.value("enrollment[start_at]")).await?;
    let end_at = parse_opt_dt(&call, params.value("enrollment[end_at]")).await?;
    let limit_priv = params.boolean("enrollment[limit_privileges_to_course_section]");
    let self_enrolled = if params.has("enrollment[self_enrolled]") {
        Some(params.boolean("enrollment[self_enrolled]"))
    } else {
        None
    };

    let raw_temp_source = params
        .get("enrollment[temporary_enrollment_source_user_id]")
        .filter(|s| !s.is_empty());
    let raw_temp_pairing = params
        .get("enrollment[temporary_enrollment_pairing_id]")
        .filter(|s| !s.is_empty());
    let (temp_source, temp_pairing) = if temp_enabled && raw_temp_source.is_some() && raw_temp_pairing.is_some() {
        (
            Some(local_id(&call, raw_temp_source.unwrap()).await?),
            Some(local_id(&call, raw_temp_pairing.unwrap()).await?),
        )
    } else {
        (None, None)
    };

    // Determine desired `workflow_state` exactly as `Course#enroll_user`
    let mut state = params
        .get("enrollment[enrollment_state]")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let user_registered = target_user.workflow_state == "registered";
    if state.is_none() && (resolved_type == "ObserverEnrollment" || raw_temp_source.is_some()) && user_registered {
        state = Some("active".into());
    }
    let course_available = course.workflow_state == "available";
    let mut state = state.unwrap_or_else(|| if course_available { "invited".into() } else { "creation_pending".into() });
    let is_admin_type = matches!(
        resolved_type.as_str(),
        "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
    );
    if is_admin_type {
        if state == "creation_pending" {
            state = "invited".into();
        }
    } else if state == "invited" && !course_available {
        state = "creation_pending".into();
    }

    let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    let term_overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
    let chain = store::account_chain_ids(pool, course.account_id).await?;

    let mut tx = pool.begin().await?;
    let existing = store::find_existing_enrollment(
        &mut *tx,
        course.id,
        sec.id,
        target_user.id,
        &resolved_type,
        role.id,
        associated_user_id,
    )
    .await?;

    let was = existing.as_ref().map(|ex| ex.workflow_state.clone());
    // `notify=true` saves with broadcasts (`no_notify` saves without): plan
    // them against the state the save below writes, before it writes
    let mut broadcast = crate::notifications_enrollment::EnrollmentBroadcast::default();
    if params.boolean("enrollment[notify]") {
        let planned = match was.as_deref() {
            Some(w) if w == "active" => w.to_string(),
            Some(_) | None => state.clone(),
        };
        let (es, _, _) = compute_enrollment_state(
            &planned, &resolved_type, start_at, end_at, &course, &sec, term.as_ref(), &term_overrides, now,
        );
        let save = crate::notifications_enrollment::EnrollmentSave {
            user_id: target_user.id,
            user_registered,
            kind: &resolved_type,
            self_enrolled: self_enrolled == Some(true),
            course_id: course.id,
            course_created: course.workflow_state == "created",
            root_account_id: course.root_account_id,
            section_id: sec.id,
            new_record: was.is_none(),
            was: was.as_deref(),
            state: &planned,
            effective: &es,
            re_send: false,
        };
        broadcast.plan(&call.ctx, &save).await?;
    }
    let (enrollment_id, final_wf_state) = if let Some(ex) = existing {
        let mut wf = ex.workflow_state.clone();
        let mut sec_id = ex.course_section_id;
        let mut clear_sis = false;
        if ex.workflow_state != "active" {
            if ex.workflow_state == "deleted" {
                clear_sis = true;
            }
            let needs_change = matches!(ex.workflow_state.as_str(), "completed" | "rejected" | "deleted")
                || ex.workflow_state != state;
            if sec_id != sec.id && (needs_change || ex.course_id != course.id) {
                sec_id = sec.id;
            }
            if needs_change && wf != state {
                wf = state.clone();
            }
        }
        store::update_enrollment_reused(
            &mut *tx,
            ex.id,
            course.id,
            sec_id,
            &wf,
            limit_priv,
            self_enrolled,
            start_at,
            end_at,
            temp_source,
            temp_pairing,
            clear_sis,
            now,
        )
        .await?;
        (ex.id, wf)
    } else {
        let uuid = random_uuid();
        let eid = store::insert_enrollment(
            &mut *tx,
            &NewEnrollment {
                user_id: target_user.id,
                course_id: course.id,
                kind: &resolved_type,
                uuid: &uuid,
                workflow_state: &state,
                course_section_id: sec.id,
                root_account_id: course.root_account_id,
                role_id: role.id,
                associated_user_id,
                self_enrolled,
                limit_privileges_to_course_section: limit_priv,
                start_at,
                end_at,
                temporary_enrollment_source_user_id: temp_source,
                temporary_enrollment_pairing_id: temp_pairing,
            },
            now,
        )
        .await?;
        (eid, state)
    };

    let (es_state, es_start, es_until) = compute_enrollment_state(
        &final_wf_state,
        &resolved_type,
        start_at,
        end_at,
        &course,
        &sec,
        term.as_ref(),
        &term_overrides,
        now,
    );
    // a new enrollment's create callback saves a blank state row first
    for _ in 0..if was.is_none() { 2 } else { 1 } {
        store::upsert_enrollment_state(&mut *tx, enrollment_id, course.root_account_id, &es_state, es_start, es_until, false, now)
            .await?;
    }

    if course.workflow_state == "created" && is_admin_type {
        store::claim_course(&mut *tx, course.id, now).await?;
    }
    store::ensure_user_account_associations(&mut *tx, target_user.id, &chain, course.root_account_id, now).await?;
    store::touch_user(&mut *tx, target_user.id, now).await?;
    if let Some(aid) = associated_user_id {
        store::touch_user(&mut *tx, aid, now).await?;
    }
    // `StudentEnrollment#restore_submissions_and_scores` (after_save; its
    // `delay_if_production` runs inline, as on the test server)
    if was.as_deref() == Some("deleted")
        && final_wf_state == "completed"
        && matches!(resolved_type.as_str(), "StudentEnrollment" | "StudentViewEnrollment")
    {
        store::restore_submissions_and_scores(&mut *tx, course.id, target_user.id, enrollment_id).await?;
    }
    tx.commit().await?;
    // write-safety: after_enrollment_saved returns only AFTER_WRITE errors
    super::callbacks::after_enrollment_saved(pool, &course, enrollment_id, was.as_deref(), now).await?;
    broadcast.send(&call.ctx, enrollment_id).await?;

    let mut list = render_enrollments_json(&call, &[enrollment_id], Some(course.id), &[], false, None).await.map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(list.remove(0)))
}

async fn create_self_enrollment(
    call: &Call,
    course: &CourseRow,
    mut section: Option<SectionRow>,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let params = &call.params;
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let code = params.get("enrollment[self_enrollment_code]").unwrap_or("");

    let mut errors: Vec<&'static str> = Vec::new();
    let matched_course = if code.is_empty() {
        None
    } else {
        store::self_enrollment_course_by_code(pool, course.root_account_id, code).await?
    };
    if matched_course != Some(course.id) {
        errors.push("enrollment[self_enrollment_code] is invalid");
    }
    if params.get("enrollment[user_id]") != Some("self") {
        errors.push("enrollment[user_id] must be 'self' when self-enrolling");
    }
    if store::is_master_course(pool, course.id).await? {
        errors.push("course is not open for self-enrollment");
    }
    if !errors.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"message": errors.join(", ")}),
        )));
    }

    if section.is_none() {
        if let Some(csid) = params.get("enrollment[course_section_id]").filter(|s| !s.is_empty()) {
            section = match api_find_course_section(call, course.id, csid).await? {
                Ok(s) if s.workflow_state == "active" => Some(s),
                Ok(_) => return Ok(call.error(ApiError::NotFound)),
                Err(res) => return Ok(res),
            };
        }
    }

    let now = call.ctx.clock.now_naive();
    let is_sec_concluded = |s: &SectionRow| -> bool {
        s.restrict_enrollments_to_section_dates == Some(true)
            && s.end_at.is_some_and(|e| e < now)
    };
    if section.is_none() {
        if let Some(ds) = store::default_section(pool, course.id).await? {
            if is_sec_concluded(&ds) {
                let open = store::active_sections_for_course(pool, course.id)
                    .await?
                    .into_iter()
                    .find(|s| !is_sec_concluded(s));
                match open {
                    Some(s) => section = Some(s),
                    None => {
                        return Ok(call.error(ApiError::Json(
                            StatusCode::BAD_REQUEST,
                            json!({"message": "Course has no open sections"}),
                        )));
                    }
                }
            }
        }
    }

    // `Course#self_enrollment_enabled?`
    let acct_allowed = {
        let chain_settings = store::account_settings_chain(pool, course.account_id).await?;
        let mut allowed = false;
        for yaml in chain_settings {
            let s = Settings::parse(yaml.as_deref());
            if let Some(v) = s.str("self_enrollment").filter(|v| !v.is_empty()) {
                allowed = v == "any" || (course.sis_source_id.is_none() && v == "manually_created");
                break;
            }
        }
        allowed
    };
    let enabled = course.self_enrollment == Some(true) && acct_allowed;

    let mut user_errors: Vec<&'static str> = Vec::new();
    if !enabled {
        user_errors.push("invalid");
    } else {
        if let Some(lim) = course.self_enrollment_limit {
            if store::count_self_enrolled_students(pool, course.id).await? >= lim as i64 {
                user_errors.push("full");
            }
        }
        if is_course_concluded(course, now) {
            user_errors.push("concluded");
        }
        if store::user_is_student_in_course_including_future(pool, course.id, me).await? {
            user_errors.push("already_enrolled");
        }
    }
    if !user_errors.is_empty() {
        let errs: Vec<Value> = user_errors
            .iter()
            .map(|e| json!({"attribute": "self_enrollment_code", "type": e, "message": e}))
            .collect();
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"user": {"errors": {"self_enrollment_code": errs}}}),
        )));
    }

    let broadcast = plan_self_enrollment(&call.ctx, course, section.as_ref(), me).await?;
    let new_root = !canvas_db::auth_rows::has_user_account_association(pool, course.root_account_id, me).await?;
    let enrollment_id = self_enroll_student(pool, course, section, me, now).await?;
    crate::routes::users::merge::refresh_root_ids(call, me, new_root).await.map_err(Fallback::after_write)?;
    broadcast.send(&call.ctx, enrollment_id).await?;
    copy_self_enrollment_login(call, me, course.root_account_id).await.map_err(Fallback::after_write)?;
    store::save_user_default_preferences(pool, me).await.map_err(Fallback::after_write)?;

    let mut list =
        render_enrollments_json(call, &[enrollment_id], Some(course.id), &[], false, None)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(list.remove(0)))
}

/// User#find_or_initialize_pseudonym_for_account, called after the
/// enrollment is accepted. A trusted login or no eligible template is a no-op.
async fn copy_self_enrollment_login(call: &Call, user: i64, root: i64) -> Result<(), Fallback> {
    use canvas_db::auth_rows as auth;
    use crate::routes::auth::crypto::{authlogic_hex_token, friendly_token};
    let pool = call.ctx.app.db.default_pool();
    if store::user_has_pseudonym_in_account(pool, user, root).await? {
        return Ok(());
    }
    // Account#trusted_account_ids in OSS contains only the site admin.
    let site = crate::site_admin::id(&call.ctx).await?;
    if crate::routes::users::user_list::trusted_pseudonym(pool, user, root, &[site]).await?.is_some() {
        return Ok(());
    }
    let default = crate::site_admin::default_id(&call.ctx).await?;
    let mut templates = auth::list_pseudonyms_for_user(pool, user).await?;
    templates.sort_by_key(|p| (p.account_id != site, p.account_id != default, p.position));
    for p in templates {
        if p.workflow_state != "active" || p.password_auto_generated == Some(true)
            || canvas_db::accounts_ext_rows::first_active_auth_provider_type(pool, p.account_id)
                .await?.is_some_and(|kind| kind != "canvas" && kind != "ldap")
            || auth::exists_active_pseudonym_by_unique_id(pool, root, &p.unique_id_normalized).await?
        {
            continue;
        }
        let now = call.ctx.clock.now_naive();
        auth::insert_pseudonym(pool, &auth::NewPseudonym {
            user_id: user,
            account_id: root,
            workflow_state: "active",
            unique_id: &p.unique_id,
            unique_id_normalized: &p.unique_id_normalized,
            crypted_password: &p.crypted_password,
            password_salt: &p.password_salt,
            persistence_token: &authlogic_hex_token(),
            single_access_token: &friendly_token(20),
            perishable_token: &friendly_token(20),
            password_auto_generated: None,
            sis_user_id: None,
            integration_id: None,
            authentication_provider_id: None,
            declared_user_type: None,
            now,
        }).await?;
        break;
    }
    Ok(())
}

fn is_course_concluded(c: &CourseRow, now: NaiveDateTime) -> bool {
    if c.workflow_state == "completed" {
        return true;
    }
    if c.restrict_enrollments_to_course_dates == Some(true) {
        return c.conclude_at.is_some_and(|e| e < now);
    }
    false
}

/// Computes `EnrollmentState#recalculate_state` for an enrollment.
pub(crate) fn compute_enrollment_state(
    wf_state: &str,
    kind: &str,
    e_start: Option<NaiveDateTime>,
    e_end: Option<NaiveDateTime>,
    course: &CourseRow,
    sec: &SectionRow,
    term: Option<&store::TermRow>,
    overrides: &[store::TermOverrideRow],
    now: NaiveDateTime,
) -> (String, Option<NaiveDateTime>, Option<NaiveDateTime>) {
    if !matches!(wf_state, "invited" | "active") {
        return (wf_state.to_string(), None, None);
    }
    if course.workflow_state == "completed" {
        return ("completed".to_string(), None, None);
    }
    let is_admin = matches!(kind, "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment");
    let term_range = || -> (Option<NaiveDateTime>, Option<NaiveDateTime>) {
        let Some(t) = term else { return (None, None) };
        let ov = overrides.iter().find(|o| o.enrollment_type.as_deref() == Some(kind));
        let s = ov.and_then(|o| o.start_at).or(if is_admin { None } else { t.start_at });
        let e = ov.and_then(|o| o.end_at).or(t.end_at);
        (s, e)
    };

    let mut ranges = Vec::new();
    if e_start.is_some() && e_end.is_some() {
        ranges.push((e_start, e_end));
    } else if sec.restrict_enrollments_to_section_dates == Some(true) {
        ranges.push((sec.start_at, sec.end_at));
        if is_admin && term.is_some() {
            ranges.push(term_range());
        }
    } else if course.restrict_enrollments_to_course_dates == Some(true) {
        ranges.push((course.start_at, course.conclude_at));
        if is_admin && term.is_some() {
            ranges.push(term_range());
        }
    } else if term.is_some() {
        ranges.push(term_range());
    } else {
        ranges.push((None, None));
    }

    if let Some(&(s, e)) = ranges.iter().find(|&&(s, e)| s.is_none_or(|s| s <= now) && e.is_none_or(|e| now <= e)) {
        return (wf_state.to_string(), s, e);
    }
    let global_start = ranges
        .iter()
        .filter_map(|&(s, e)| match (s, e) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        })
        .min();

    match global_start {
        None => (wf_state.to_string(), None, None),
        Some(gs) if gs < now => {
            let ended_at = ranges.iter().filter_map(|&(_, e)| e).min();
            ("completed".to_string(), ended_at, None)
        }
        // `fake_student?`: the student view may use the course before it starts
        Some(_) if kind == "StudentViewEnrollment" => (wf_state.to_string(), None, None),
        Some(gs) => {
            let st = if !is_admin {
                if wf_state == "active" { "pending_active" } else { "pending_invited" }
            } else {
                "inactive"
            };
            (st.to_string(), None, Some(gs))
        }
    }
}

// ---------------------------------------------------------------------------
// `#destroy`, `#accept`, `#reject`, `#reactivate`, `#bulk_enrollment`
// ---------------------------------------------------------------------------

async fn can_delete_enrollment(call: &Call, course: &CourseRow, e: &store::EnrollmentRow) -> Result<bool, Fallback> {
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id)],
        ..Default::default()
    };
    Perm::load(call, &scope)
        .await?
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            if e.kind == "StudentViewEnrollment" {
                return p.grants(c, Some(UserId(me)), "use_student_view");
            }
            let right = match e.kind.as_str() {
                "TeacherEnrollment" => "remove_teacher_from_course",
                "TaEnrollment" => "remove_ta_from_course",
                "DesignerEnrollment" => "remove_designer_from_course",
                "ObserverEnrollment" => "remove_observer_from_course",
                "StudentEnrollment" => "remove_student_from_course",
                _ => return false,
            };
            p.grants(c, Some(UserId(me)), right)
                && (e.user_id != me || p.grants(p.account(AccountId(course.account_id)), Some(UserId(me)), "allow_course_admin_actions"))
                && course.id == e.course_id
        })
        .await
}

async fn can_conclude_enrollment(call: &Call, course: &CourseRow, e: &store::EnrollmentRow) -> Result<bool, Fallback> {
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    Perm::load(call, &scope)
        .await?
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (e.kind == "StudentEnrollment"
                && p.grants(c, Some(UserId(me)), "manage_students")
                && course.id == e.course_id)
                || p.grants(c, Some(UserId(me)), "allow_course_admin_actions")
        })
        .await
}

/// `DELETE /api/v1/courses/:course_id/enrollments/:id(.json)`.
pub async fn destroy(call: Call, raw_course: String, raw_id: String, lang: Option<String>) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match api_find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english_course(&call, &course).await?;
    let id = local_id(&call, crate::api::format::api_id(&raw_id)?).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(e) = store::enrollment_in_course(pool, course.id, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let task = call.params.get("task").unwrap_or("conclude");
    let allowed = match task {
        "delete" | "deactivate" | "inactivate" => can_delete_enrollment(&call, &course, &e).await?,
        _ => can_conclude_enrollment(&call, &course, &e).await?,
    };
    if !allowed {
        return Ok(unauthorized(&call));
    }

    use super::callbacks::Event;
    let event = match task {
        "delete" => Event::Destroy,
        "deactivate" | "inactivate" => Event::Deactivate,
        _ => Event::Conclude,
    };
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    super::callbacks::transition(pool, &course, &e, event, &zone, call.ctx.clock.now_naive()).await?;

    let mut list = render_enrollments_json(&call, &[e.id], Some(course.id), &[], false, None).await.map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(list.remove(0)))
}

/// `Enrollment#accept!` for an invited enrollment (REST accept and GraphQL
/// `AcceptEnrollmentInvitation`): the workflow state, the recalculated
/// `enrollment_states` row and the user's touch. `Ok(false)` when the
/// enrollment's state by date isn't `invited` (no current invitation).
pub(crate) async fn accept_invited_enrollment(
    pool: &canvas_db::PgPool,
    course_id: i64,
    enrollment_id: i64,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    let Some(plan) = plan_invitation(pool, course_id, enrollment_id, now).await? else {
        return Ok(false);
    };
    let mut tx = pool.begin().await?;
    plan.apply(&mut tx, now).await?;
    tx.commit().await?;
    finish_invitation(pool, &plan, now).await.map_err(Fallback::after_write)?;
    Ok(true)
}

pub(crate) async fn plan_invitation(
    pool: &canvas_db::PgPool,
    course_id: i64,
    enrollment_id: i64,
    now: NaiveDateTime,
) -> Result<Option<store::InvitationAcceptance>, Fallback> {
    let course = store::course_by_id(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let e = store::enrollment_in_course(pool, course_id, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let sec = store::section_by_id(pool, e.course_section_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    let overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
    let (cur_es, _, _) = compute_enrollment_state(
        "invited",
        &e.kind,
        e.start_at,
        e.end_at,
        &course,
        &sec,
        term.as_ref(),
        &overrides,
        now,
    );
    if cur_es != "invited" {
        return Ok(None);
    }
    let (es_state, es_start, es_until) = compute_enrollment_state(
        "active",
        &e.kind,
        e.start_at,
        e.end_at,
        &course,
        &sec,
        term.as_ref(),
        &overrides,
        now,
    );

    let conferences = if es_state == "active" && e.kind != "StudentViewEnrollment" {
        invite_all_conference_ids(pool, course.id, &e.kind).await?
    } else {
        Vec::new()
    };
    Ok(Some(store::InvitationAcceptance {
        enrollment: e, state: es_state, started_at: es_start, valid_until: es_until, conferences,
    }))
}

/// `sync_to_invite_all_conferences`: the course's active conferences with
/// `invite_all` that take an enrollment of `kind`.
pub(crate) async fn invite_all_conference_ids(pool: &canvas_db::PgPool, course_id: i64, kind: &str) -> Result<Vec<i64>, Fallback> {
    use canvas_db::groups_collab_store as groups;
    // `web_conferences.active`: every web_conferencing plugin's type, enabled or not
    let types = ["BigBlueButton".to_owned(), "Wimba".to_owned()];
    let mut out = Vec::new();
    for conf in groups::list_context_conferences(pool, "Course", course_id, &types, None).await? {
        let settings = canvas_policy::facts::Settings::parse(conf.settings.as_deref());
        if settings.truthy("invite_all") && !(settings.truthy("remove_observers") && kind == "ObserverEnrollment") {
            out.push(conf.id);
        }
    }
    Ok(out)
}

pub(crate) async fn finish_invitation(
    pool: &canvas_db::PgPool,
    plan: &store::InvitationAcceptance,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let e = &plan.enrollment;
    // `update_cached_due_dates` (after_commit); `accept`'s final score
    // recompute is the caller's
    if e.kind == "StudentEnrollment" || e.kind == "StudentViewEnrollment" {
        let ids = canvas_db::courses_rows::course_active_assignment_ids(pool, e.course_id).await?;
        canvas_db::modules_rows::recompute_slm_for_users(pool, e.course_id, e.root_account_id, &ids, &[e.user_id], now)
            .await?;
    }

    Ok(())
}

/// `POST /api/v1/courses/:course_id/enrollments/:id/accept(.json)`.
pub async fn accept(call: Call, raw_course: String, raw_id: String, lang: Option<String>) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match api_find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english_course(&call, &course).await?;
    let id = local_id(&call, crate::api::format::api_id(&raw_id)?).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(e) = store::enrollment_in_course(pool, course.id, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    if e.user_id != me {
        return Ok(unauthorized(&call));
    }
    if e.workflow_state == "active" {
        return Ok(call.json(json!({"success": true})));
    }
    if e.workflow_state == "inactive" {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"error": "membership not activated"}))));
    }
    if e.self_enrolled == Some(true) {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"error": "self enroll"}))));
    }
    if e.workflow_state != "invited" && e.workflow_state != "rejected" {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"error": "no current invitation"}))));
    }
    let now = call.ctx.clock.now_naive();
    if !accept_invited_enrollment(pool, course.id, e.id, now).await? {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"error": "no current invitation"}))));
    }
    // `Enrollment.recompute_final_score_in_singleton` (inline outside production)
    if e.kind == "StudentEnrollment" {
        canvas_db::grade_calculator::recompute_final_score(pool, &[e.user_id], course.id, now, Default::default()).await?;
    }

    Ok(call.json(json!({"success": true})))
}

/// `Enrollment#reject!` for an invited enrollment (REST reject and GraphQL
/// `RejectEnrollmentInvitation`); `Ok(false)` when it isn't invited by date.
pub(crate) async fn reject_invited_enrollment(
    pool: &canvas_db::PgPool,
    course_id: i64,
    enrollment_id: i64,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    let course = store::course_by_id(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let e = store::enrollment_in_course(pool, course_id, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let sec = store::section_by_id(pool, e.course_section_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    let overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
    let (cur_es, _, _) = compute_enrollment_state(
        "invited",
        &e.kind,
        e.start_at,
        e.end_at,
        &course,
        &sec,
        term.as_ref(),
        &overrides,
        now,
    );
    if cur_es != "invited" {
        return Ok(false);
    }
    // an invitation isn't restorable, so no observer link is created and
    // no root association is gained
    super::callbacks::transition(pool, &course, &e, super::callbacks::Event::Reject, &crate::routes::calendar::tz::CalTz::utc(), now).await?;
    Ok(true)
}

/// `POST /api/v1/courses/:course_id/enrollments/:id/reject(.json)`.
pub async fn reject(call: Call, raw_course: String, raw_id: String, lang: Option<String>) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match api_find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english_course(&call, &course).await?;
    let id = local_id(&call, crate::api::format::api_id(&raw_id)?).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(e) = store::enrollment_in_course(pool, course.id, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    if e.user_id != me {
        return Ok(unauthorized(&call));
    }
    if e.workflow_state == "rejected" {
        return Ok(call.json(json!({"success": true})));
    }
    if e.workflow_state == "inactive" {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"error": "membership not activated"}))));
    }
    if e.self_enrolled == Some(true) {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"error": "self enroll"}))));
    }
    if e.workflow_state != "invited" {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"error": "no current invitation"}))));
    }
    let now = call.ctx.clock.now_naive();
    if !reject_invited_enrollment(pool, course.id, e.id, now).await? {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"error": "no current invitation"}))));
    }

    Ok(call.json(json!({"success": true})))
}

/// `PUT /api/v1/courses/:course_id/enrollments/:id/reactivate(.json)`.
pub async fn reactivate(call: Call, raw_course: String, raw_id: String, lang: Option<String>) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match api_find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english_course(&call, &course).await?;
    let id = local_id(&call, crate::api::format::api_id(&raw_id)?).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(e) = store::enrollment_in_course(pool, course.id, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if !can_delete_enrollment(&call, &course, &e).await? {
        return Ok(unauthorized(&call));
    }
    if e.workflow_state != "inactive" {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"error": "enrollment not inactive"}))));
    }
    super::callbacks::transition(pool, &course, &e, super::callbacks::Event::Reactivate, &crate::routes::calendar::tz::CalTz::utc(), call.ctx.clock.now_naive()).await?;

    let mut list = render_enrollments_json(&call, &[e.id], Some(course.id), &[], false, None).await.map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(list.remove(0)))
}

/// `POST /api/v1/accounts/:account_id/bulk_enrollment(.json)`.
/// Validates params and per-course permissions in Rust; falls back to Rails
/// only when enqueueing the `Enrollment::BulkUpdate` delayed job.
pub async fn bulk_enrollment(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match api_find_account(&call, &raw_account, false).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let params = &call.params;

    let user_ids = ruby_array(params, "user_ids").unwrap_or_default();
    let course_ids = ruby_array(params, "course_ids").unwrap_or_default();
    let mut enrollment_type = params
        .get("enrollment_type")
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut role: Option<RoleRow> = None;
    if let Some(rid_raw) = params.get("enrollment_role_id").filter(|s| !s.is_empty()) {
        let chain = store::account_chain_ids(pool, account.id).await?;
        let found = match rid_raw.parse::<i64>().ok() {
            Some(id) => store::role_by_id(pool, id)
                .await?
                .filter(|r| r.workflow_state == "built_in" || r.account_id.is_some_and(|a| chain.contains(&a))),
            None => None,
        };
        let Some(r) = found.filter(|r| is_course_role(&r.base_role_type)) else {
            return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"errors": "Invalid role"}))));
        };
        if r.workflow_state == "inactive" {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": "Cannot create an enrollment with this role because it is inactive."}),
            )));
        }
        if enrollment_type.is_none() {
            enrollment_type = Some(r.base_role_type.clone());
        }
        role = Some(r);
    }

    let enrollment_type = enrollment_type.unwrap_or_else(|| "StudentEnrollment".into());
    if let Some(ref r) = role {
        if enrollment_type != r.base_role_type {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": "The specified type must match the base type for the role"}),
            )));
        }
    }
    if !VALID_ENROLLMENT_TYPES.contains(&enrollment_type.as_str()) {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"errors": "Invalid enrollment type."}),
        )));
    }
    if !user_ids.is_empty() && !course_ids.is_empty() && user_ids.len() * course_ids.len() > 500 {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"errors": "Too many users to enroll at once."}),
        )));
    }

    let create_perm = match enrollment_type.as_str() {
        "TeacherEnrollment" => "add_teacher_to_course",
        "TaEnrollment" => "add_ta_to_course",
        "DesignerEnrollment" => "add_designer_to_course",
        "StudentEnrollment" => "add_student_to_course",
        "ObserverEnrollment" => "add_observer_to_course",
        _ => return Ok(unauthorized(&call)),
    };
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    for raw_cid in &course_ids {
        let c = match api_find_course(&call, raw_cid).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        if c.template == Some(true)
            || (matches!(enrollment_type.as_str(), "StudentEnrollment" | "ObserverEnrollment")
                && store::is_master_course(pool, c.id).await?)
        {
            return Ok(unauthorized(&call));
        }
        let scope = GroupScope { users: vec![UserId(me)], courses: vec![CourseId(c.id)], ..Default::default() };
        let ok = Perm::load(&call, &scope)
            .await?
            .ask(|p| p.grants(&p.facts.courses[&CourseId(c.id)], Some(UserId(me)), create_perm))
            .await?;
        if !ok {
            return Ok(unauthorized(&call));
        }
    }

    // EnrollmentsApiController#bulk_enrollment (`app/controllers/enrollments_api_controller.rb:917-929`)
    use canvas_jobs::queue::priority;
    use canvas_jobs::ruby::{
        RubyValue, Target as RubyTarget, progress_job_options, progress_process_job,
        shard_id_from_default,
    };
    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let progress = canvas_jobs::progress::create(
        &mut tx,
        "bulk_enrollment",
        "Account",
        account.id,
        Some(me),
        now,
    )
    .await?;
    let mut opts = progress_job_options(shard_id_from_default(default_shard));
    opts.priority = priority::NORMAL;
    opts.run_at = Some(now);

    let to_ruby_str_or_nil = |k: &str| match params.get(k) {
        Some(s) => RubyValue::Str(s.to_string()),
        None => RubyValue::Nil,
    };
    let kwargs = vec![
        (
            "user_ids".into(),
            RubyValue::Array(user_ids.into_iter().map(RubyValue::Str).collect()),
        ),
        (
            "course_ids".into(),
            RubyValue::Array(course_ids.into_iter().map(RubyValue::Str).collect()),
        ),
        ("enrollment_type".into(), RubyValue::Str(enrollment_type)),
        (
            "role_id".into(),
            role.as_ref().map(|r| RubyValue::Int(r.id)).unwrap_or(RubyValue::Nil),
        ),
        ("start_at".into(), to_ruby_str_or_nil("start_at")),
        ("end_at".into(), to_ruby_str_or_nil("end_at")),
    ];
    let target = RubyTarget::Object {
        class: "Enrollment::BulkUpdate".into(),
        ivars: vec![
            (
                RubyValue::Str("context".into()),
                RubyValue::ActiveRecord {
                    class: "Account".into(),
                    id: account.id,
                },
            ),
            (
                RubyValue::Str("current_user".into()),
                RubyValue::ActiveRecord {
                    class: "User".into(),
                    id: me,
                },
            ),
        ],
    };
    progress_process_job(
        &mut tx,
        &progress,
        target,
        "bulk_enrollment",
        vec![],
        kwargs,
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    tx.commit().await?;
    Ok(call.json(progress.json(None, &call.origin)))
}

#[allow(dead_code)]
fn _keep() {
    let _ = unauthorized_with_no_cache;
}

/// `self_enroll_student`'s broadcasts, planned before its writes: its first
/// save is self-enrolled (no invitation), and `accept` moves an enrollment
/// the save left invited or creation_pending to active, which broadcasts
/// `enrollment_accepted` to the section's admins.
pub(crate) async fn plan_self_enrollment(
    ctx: &crate::ctx::Ctx,
    course: &CourseRow,
    section: Option<&SectionRow>,
    me: i64,
) -> Result<crate::notifications_enrollment::EnrollmentBroadcast, Fallback> {
    let pool = ctx.app.db.default_pool();
    let section_id = match section {
        Some(s) => s.id,
        None => store::default_section(pool, course.id).await?.map_or(0, |s| s.id),
    };
    let existing = match store::built_in_role(pool, "StudentEnrollment", course.root_account_id).await? {
        Some(role) if me > 0 => {
            let mut conn = pool.acquire().await?;
            store::find_existing_enrollment(&mut conn, course.id, section_id, me, "StudentEnrollment", role.id, None).await?
        }
        _ => None,
    };
    let before_accept = match existing.as_ref().map(|e| e.workflow_state.as_str()) {
        Some("active") => "active",
        _ if course.workflow_state == "available" => "invited",
        _ => "creation_pending",
    };
    let save = crate::notifications_enrollment::EnrollmentSave {
        user_id: me,
        user_registered: true,
        kind: "StudentEnrollment",
        self_enrolled: true,
        course_id: course.id,
        course_created: course.workflow_state == "created",
        root_account_id: course.root_account_id,
        section_id,
        new_record: false,
        was: Some(before_accept),
        state: "active",
        effective: "active",
        re_send: false,
    };
    let mut broadcast = crate::notifications_enrollment::EnrollmentBroadcast::default();
    broadcast.plan(ctx, &save).await?;
    Ok(broadcast)
}

/// `Course#self_enroll_student` without the login copy (the caller checks):
/// an active, self-enrolled StudentEnrollment in `section` or the default
/// section, its enrollment state, the user's account associations, the save
/// callbacks, and `accept`'s final score recompute.
pub(crate) async fn self_enroll_student(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    section: Option<SectionRow>,
    me: i64,
    now: NaiveDateTime,
) -> Result<i64, Fallback> {
    let sec = match section {
        Some(s) => s,
        None => match store::default_section(pool, course.id).await? {
            Some(s) => s,
            None => store::create_default_section(pool, course, now).await?,
        },
    };
    let Some(role) = store::built_in_role(pool, "StudentEnrollment", course.root_account_id).await?
    else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    let term_overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
    let chain = store::account_chain_ids(pool, course.account_id).await?;

    let mut tx = pool.begin().await?;
    let existing = store::find_existing_enrollment(
        &mut *tx,
        course.id,
        sec.id,
        me,
        "StudentEnrollment",
        role.id,
        None,
    )
    .await?;
    let was = existing.as_ref().map(|ex| ex.workflow_state.clone());
    let enrollment_id = if let Some(ex) = existing {
        store::update_enrollment_reused(
            &mut *tx,
            ex.id,
            course.id,
            sec.id,
            "active",
            ex.limit_privileges_to_course_section,
            Some(true),
            ex.start_at,
            ex.end_at,
            ex.temporary_enrollment_source_user_id,
            ex.temporary_enrollment_pairing_id,
            false,
            now,
        )
        .await?;
        ex.id
    } else {
        let uuid = random_uuid();
        store::insert_enrollment(
            &mut *tx,
            &NewEnrollment {
                user_id: me,
                course_id: course.id,
                kind: "StudentEnrollment",
                uuid: &uuid,
                workflow_state: "active",
                course_section_id: sec.id,
                root_account_id: course.root_account_id,
                role_id: role.id,
                associated_user_id: None,
                self_enrolled: Some(true),
                limit_privileges_to_course_section: false,
                start_at: None,
                end_at: None,
                temporary_enrollment_source_user_id: None,
                temporary_enrollment_pairing_id: None,
            },
            now,
        )
        .await?
    };

    let (es_state, es_start, es_until) = compute_enrollment_state(
        "active",
        "StudentEnrollment",
        None,
        None,
        course,
        &sec,
        term.as_ref(),
        &term_overrides,
        now,
    );
    // a new enrollment's create callback saves a blank state row first, then
    // the save and `accept` each recalculate it
    for _ in 0..if was.is_none() { 3 } else { 1 } {
        store::upsert_enrollment_state(&mut *tx, enrollment_id, course.root_account_id, &es_state, es_start, es_until, false, now)
            .await?;
    }
    store::ensure_user_account_associations(&mut *tx, me, &chain, course.root_account_id, now)
        .await?;
    store::touch_user(&mut *tx, me, now).await?;
    tx.commit().await?;
    // write-safety: after_enrollment_saved returns only AFTER_WRITE errors
    super::callbacks::after_enrollment_saved(pool, course, enrollment_id, was.as_deref(), now).await?;
    // `accept(force: true)`: `Enrollment.recompute_final_score_in_singleton`
    canvas_db::grade_calculator::recompute_final_score(pool, &[me], course.id, now, Default::default())
        .await
        .map_err(Fallback::after_write)?;
    Ok(enrollment_id)
}

/// `PUT /api/v1/courses/:course_id/users/:user_id/last_attended`
/// (`enrollments_api#last_attended`): `require_context`, then
/// `authorized_action(@context, @current_user, [:view_all_grades, :manage_grades])`.
pub async fn last_attended(call: Call, raw_course: String, raw_user: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match api_find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let scope = GroupScope {
        users: me.into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id)],
        ..Default::default()
    };
    let allowed = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            p.grants(c, me, "view_all_grades") || p.grants(c, me, "manage_grades")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    // `Time.zone.parse(params[:date])`
    let date = match call.params.value("date") {
        None | Some(Param::Null) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of nil into String".into()));
        }
        Some(Param::List(_)) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of Array into String".into()));
        }
        Some(Param::Bool(b)) => {
            return Err(Fallback::raised("TypeError", format!("no implicit conversion of {b} into String")));
        }
        Some(Param::Hash(_)) => {
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of ActionController::Parameters into String".into(),
            ));
        }
        Some(p) => p.text().unwrap_or_default(),
    };
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let Some(at) = crate::time_parse::zone_parse(&zone, date, call.ctx.clock.now_naive())? else {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"message": "Invalid date time input"}))));
    };
    // `where(course_id: params[:course_id], user_id: params[:user_id])`: AR casts non-numeric to 0 (updates 0 rows)
    if let (Some(course_id), Some(user_id)) = (
        crate::api::find::where_id(&raw_course),
        crate::api::find::where_id(&raw_user),
    ) {
        let pool = call.ctx.app.db.default_pool();
        store::set_last_attended(pool, course_id, user_id, at).await?;
    }
    Ok(call.json(json!({ "date": crate::time_parse::oj_time(&zone, at) })))
}
