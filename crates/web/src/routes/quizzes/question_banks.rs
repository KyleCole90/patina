//! Question Banks & Assessment Questions routes (`QuestionBanksController` &
//! `AssessmentQuestionsController`) for Course, Account, and User contexts:
//! - `GET/POST /courses/{course_id}/question_banks`
//! - `GET/POST /accounts/{account_id}/question_banks`
//! - `GET      /users/{user_id}/question_banks`
//! - `PUT/DELETE/POST /courses/{course_id}/question_banks/{id}`
//! - `PUT/DELETE/POST /accounts/{account_id}/question_banks/{id}`
//! - `GET  /courses/{course_id}/question_banks/{id}/questions`
//! - `GET  /accounts/{account_id}/question_banks/{id}/questions`
//! - `POST /courses/{course_id}/question_banks/{id}/bookmark`
//! - `POST /accounts/{account_id}/question_banks/{id}/bookmark`
//! - `POST /courses/{course_id}/question_banks/{id}/move_questions`
//! - `POST /accounts/{account_id}/question_banks/{id}/move_questions`
//! - `POST /courses/{course_id}/question_banks/{id}/assessment_questions`
//! - `POST /accounts/{account_id}/question_banks/{id}/assessment_questions`
//! - `PUT/DELETE/POST /courses/{course_id}/question_banks/{id}/assessment_questions/{aq_id}`
//! - `PUT/DELETE/POST /accounts/{account_id}/question_banks/{id}/assessment_questions/{aq_id}`
//!
//! Security: enforces `AssessmentQuestionBank` policy (`read_question_banks` +
//! `manage_assignments_{add,edit,delete}` or bookmarked bank for `:read`) and
//! `AssessmentQuestion` policy (`manage_assignments_{add,edit,delete}`) before
//! any read or mutation.

use std::collections::HashSet;
use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::http::header::ACCEPT;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml;
use canvas_db::feature_flags::ContextRef;
use canvas_db::outcomes_rubrics_rows::{
    self as ordb, LearningOutcomeGroupRow, OutcomeCalculationMethodRow, OutcomeProficiencyRatingRow,
};
use canvas_db::outcomes_rubrics_writes as orw;
use canvas_db::quizzes_store::{self as qdb, AssessmentQuestionBankRow, AssessmentQuestionRow};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::super::accounts::{self, Perm as AccountPerm};
use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized,
};
use super::common::{
    decode_yaml_json, eval_course_perms, fmt_time, json_to_yaml, load_course_perm, parse_id,
};
use super::edit_page::{
    render_display_answer, render_display_question_for_bank, render_equations_help,
    render_form_answer_template, render_form_question_template, render_move_handle,
};
use super::questions_crud::{build_question_data_pub, param_to_json_pub};
use super::show_page::{datetime_string_local, html_escape, masked_csrf_token};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page as ApiPage, Param};
use crate::page::nav;
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, AccountShell, CourseShell, Crumb, Page, Req, Shell};
use crate::redirect;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BankCtxKind {
    Course,
    Account,
    User,
}

impl BankCtxKind {
    fn db_type(self) -> &'static str {
        match self {
            BankCtxKind::Course => "Course",
            BankCtxKind::Account => "Account",
            BankCtxKind::User => "User",
        }
    }

    fn url_prefix(self, id: i64) -> String {
        match self {
            BankCtxKind::Course => format!("/courses/{id}"),
            BankCtxKind::Account => format!("/accounts/{id}"),
            BankCtxKind::User => format!("/users/{id}"),
        }
    }
}

struct BankCtxPerms {
    ctx_type: &'static str,
    ctx_id: i64,
    ctx_name: String,
    root_account_id: i64,
    read_question_banks: bool,
    manage_assignments_add: bool,
    manage_assignments_edit: bool,
    manage_assignments_delete: bool,
}

impl BankCtxPerms {
    fn can_create_bank(&self) -> bool {
        self.read_question_banks && self.manage_assignments_add
    }
    fn can_update_bank(&self) -> bool {
        self.read_question_banks && self.manage_assignments_edit
    }
    fn can_delete_bank(&self) -> bool {
        self.read_question_banks && self.manage_assignments_delete
    }
    fn can_read_bank(&self, bookmarked: bool) -> bool {
        self.read_question_banks || bookmarked
    }
}

fn wants_json_req(req: &Request) -> bool {
    let accept = crate::api::format::negotiated_accept(req.headers()).unwrap_or("").to_ascii_lowercase();
    if accept.contains("application/json") || accept.contains("+json") {
        return true;
    }
    if accept.contains("text/html") {
        return false;
    }
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

fn wants_json_parts(accept: Option<&str>, is_xhr: bool) -> bool {
    if let Some(a) = accept.filter(|a| is_xhr || !crate::api::format::browser_like_accept(a)) {
        let lower = a.to_ascii_lowercase();
        if lower.contains("application/json") || lower.contains("+json") {
            return true;
        }
        if lower.contains("text/html") {
            return false;
        }
    }
    is_xhr
}

async fn resolve_bank_ctx(
    call: &Call,
    kind: BankCtxKind,
    raw_id: &str,
) -> Result<Result<BankCtxPerms, Response>, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    match kind {
        BankCtxKind::Course => {
            let course = match find_course(call, raw_id).await? {
                Ok(c) => c,
                Err(resp) => return Ok(Err(resp)),
            };
            english_context(call, &course).await?;
            let mut perm = load_course_perm(call, course.id, &[]).await?;
            let cp = eval_course_perms(&mut perm, &course, me).await?;
            let read_qb = perm
                .ask(|p| {
                    p.grants(
                        &p.facts.courses[&CourseId(course.id)],
                        me.map(UserId),
                        "read_question_banks",
                    )
                })
                .await?;
            let pool = call.ctx.app.db.default_pool();
            let course_name = canvas_db::page_env_store::course_env(pool, course.id)
                .await?
                .and_then(|c| c.name)
                .unwrap_or_default();
            Ok(Ok(BankCtxPerms {
                ctx_type: "Course",
                ctx_id: course.id,
                ctx_name: course_name,
                root_account_id: course.root_account_id,
                read_question_banks: read_qb,
                manage_assignments_add: cp.manage_assignments_add,
                manage_assignments_edit: cp.manage_assignments_edit,
                manage_assignments_delete: cp.manage_assignments_delete,
            }))
        }
        BankCtxKind::Account => {
            let account = match accounts::resolve_account(call, raw_id).await? {
                Ok(a) => a,
                Err(resp) => return Ok(Err(resp)),
            };
            accounts::english_account(call, account.id).await?;
            let root_id = if account.root_account_id != 0 {
                account.root_account_id
            } else {
                account.id
            };
            let (read_qb, add, edit, del) = account_bank_rights(call, account.id, root_id).await?;
            Ok(Ok(BankCtxPerms {
                ctx_type: "Account",
                ctx_id: account.id,
                ctx_name: account.name.clone().unwrap_or_default(),
                root_account_id: root_id,
                read_question_banks: read_qb,
                manage_assignments_add: add,
                manage_assignments_edit: edit,
                manage_assignments_delete: del,
            }))
        }
        BankCtxKind::User => {
            let Some(me_id) = me else {
                return Ok(Err(unauthorized(call)));
            };
            let uid = if raw_id == "self" {
                me_id
            } else {
                let Some(id) = parse_id(raw_id)? else {
                    return Ok(Err(call.error(ApiError::NotFound)));
                };
                id
            };
            if uid != me_id {
                return Ok(Err(unauthorized(call)));
            }
            Ok(Ok(BankCtxPerms {
                ctx_type: "User",
                ctx_id: uid,
                ctx_name: String::new(),
                root_account_id: call.ctx.domain_root_account.id,
                read_question_banks: true,
                manage_assignments_add: false,
                manage_assignments_edit: false,
                manage_assignments_delete: false,
            }))
        }
    }
}

/// The account's `read_question_banks` and `manage_assignments_{add,edit,delete}`
/// for the current user.
pub(super) async fn account_bank_rights(
    call: &Call,
    account_id: i64,
    root_id: i64,
) -> Result<(bool, bool, bool, bool), Fallback> {
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = canvas_policy::enrollment_facts::GroupScope {
        users: me.into_iter().map(UserId).collect(),
        accounts: vec![AccountId(account_id), AccountId(root_id)],
        ..Default::default()
    };
    let mut perm = AccountPerm::load(call, &scope).await?;
    perm.ask(|p| {
        let a = &p.facts.accounts[&AccountId(account_id)];
        let u = me.map(UserId);
        (
            p.grants(a, u, "read_question_banks"),
            p.grants(a, u, "manage_assignments_add"),
            p.grants(a, u, "manage_assignments_edit"),
            p.grants(a, u, "manage_assignments_delete"),
        )
    })
    .await
}

fn add_web_no_store(mut resp: Response) -> Response {
    if resp.status().is_success() || resp.status() == StatusCode::BAD_REQUEST {
        resp.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        resp.headers_mut().insert(
            axum::http::header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
    }
    resp
}

fn serialize_bank_inner(
    b: &AssessmentQuestionBankRow,
    short_name: Option<&str>,
    q_count: Option<i64>,
) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("id".into(), Value::Number(b.id.into()));
    m.insert(
        "context_id".into(),
        b.context_id.map(|v| Value::Number(v.into())).unwrap_or(Value::Null),
    );
    m.insert(
        "context_type".into(),
        b.context_type
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    m.insert(
        "title".into(),
        b.title.clone().map(Value::String).unwrap_or(Value::Null),
    );
    m.insert("workflow_state".into(), Value::String(b.workflow_state.clone()));
    m.insert("deleted_at".into(), fmt_time(b.deleted_at));
    m.insert("created_at".into(), fmt_time(Some(b.created_at)));
    m.insert("updated_at".into(), fmt_time(Some(b.updated_at)));
    m.insert(
        "migration_id".into(),
        b.migration_id
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    m.insert(
        "root_account_id".into(),
        b.root_account_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    if let Some(sn) = short_name {
        m.insert("cached_context_short_name".into(), Value::String(sn.to_string()));
    }
    if let Some(cnt) = q_count {
        m.insert("assessment_question_count".into(), Value::Number(cnt.into()));
    }
    m
}

fn serialize_bank_json(
    b: &AssessmentQuestionBankRow,
    short_name: Option<&str>,
    q_count: Option<i64>,
) -> Value {
    json!({ "assessment_question_bank": Value::Object(serialize_bank_inner(b, short_name, q_count)) })
}

fn serialize_aq_json(
    aq: &AssessmentQuestionRow,
    ctx_type: Option<&str>,
    ctx_id: Option<i64>,
) -> Result<Value, Fallback> {
    let qdata = decode_yaml_json(aq.question_data.as_deref())?.unwrap_or_else(|| json!({}));
    Ok(json!({
        "assessment_question": {
            "assessment_question_bank_id": aq.assessment_question_bank_id,
            "context_id": aq.context_id.or(ctx_id),
            "context_type": aq.context_type.as_deref().or(ctx_type),
            "created_at": fmt_time(aq.created_at),
            "deleted_at": fmt_time(aq.deleted_at),
            "id": aq.id,
            "migration_id": aq.migration_id,
            "name": aq.name,
            "position": aq.position,
            "question_data": qdata,
            "root_account_id": aq.root_account_id,
            "updated_at": fmt_time(aq.updated_at),
            "workflow_state": aq.workflow_state,
        }
    }))
}

fn serialize_aq_as_question_json(aq: &AssessmentQuestionRow) -> Result<Value, Fallback> {
    let qdata = decode_yaml_json(aq.question_data.as_deref())?.unwrap_or_else(|| json!({}));
    let qobj = qdata.as_object();
    let mut m = Map::new();
    m.insert("id".into(), Value::Number(aq.id.into()));
    m.insert(
        "assessment_question_bank_id".into(),
        aq.assessment_question_bank_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert("created_at".into(), fmt_time(aq.created_at));
    for field in [
        "question_name",
        "question_type",
        "question_text",
        "position",
        "points_possible",
        "correct_comments",
        "incorrect_comments",
        "neutral_comments",
        "correct_comments_html",
        "incorrect_comments_html",
        "neutral_comments_html",
        "answers",
        "variables",
        "formulas",
        "answer_tolerance",
        "formula_decimal_places",
        "matches",
        "matching_answer_incorrect_matches",
    ] {
        m.insert(
            field.into(),
            qobj.and_then(|o| o.get(field)).cloned().unwrap_or(Value::Null),
        );
    }
    Ok(Value::Object(m))
}

async fn version_assessment_question(
    pool: &canvas_db::PgPool, aq: &AssessmentQuestionRow, new: bool,
    leading: &[&str], now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let mut attrs = canvas_db::assignment_versions::load_table_attrs(
        pool, "assessment_questions", aq.id,
    ).await.map_err(Fallback::after_write)?;
    if let Some(data) = &aq.question_data {
        attrs.set("question_data", crate::api::raised::yaml(data).map_err(Fallback::after_write)?);
    }
    let body = if new { attrs.new_record_version_yaml() } else { attrs.version_yaml(leading) };
    qdb::insert_assessment_question_version(pool, aq.id, &body, now).await?;
    Ok(())
}

// ============================================================================
// GET /{courses,accounts,users}/{id}/question_banks (`index` — JSON + HTML)
// ============================================================================

pub async fn course_banks_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    if wants_json_req(&req) {
        let lang = accept_language(&req);
        api::serve(app, req, move |call| {
            banks_index_json_action(call, BankCtxKind::Course, course_id, lang)
        })
        .await
    } else {
        let headers = req.headers().clone();
        crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
            banks_index_html_inner(req, headers, BankCtxKind::Course, course_id)
        })
        .await
    }
}

pub async fn account_banks_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    if wants_json_req(&req) {
        let lang = accept_language(&req);
        api::serve(app, req, move |call| {
            banks_index_json_action(call, BankCtxKind::Account, account_id, lang)
        })
        .await
    } else {
        let headers = req.headers().clone();
        crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
            banks_index_html_inner(req, headers, BankCtxKind::Account, account_id)
        })
        .await
    }
}

pub async fn user_banks_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    if wants_json_req(&req) {
        let lang = accept_language(&req);
        api::serve(app, req, move |call| {
            banks_index_json_action(call, BankCtxKind::User, user_id, lang)
        })
        .await
    } else {
        let headers = req.headers().clone();
        crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
            banks_index_html_inner(req, headers, BankCtxKind::User, user_id)
        })
        .await
    }
}

/// QuestionBanksController#index shares its bank selection and policy checks across formats.
/// A bookmark grants read access but may point to a context the viewer cannot manage.
async fn index_banks(
    call: &Call,
    kind: BankCtxKind,
    id: i64,
    root_id: i64,
    can_update: bool,
) -> Result<Vec<AssessmentQuestionBankRow>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap_or(0);

    let mut banks = if kind == BankCtxKind::User {
        qdb::list_bookmarked_banks_for_user(pool, me).await?
    } else {
        qdb::list_active_banks_for_context(pool, kind.db_type(), id).await?
    };

    if call.params.get("include_bookmarked") == Some("1") && kind != BankCtxKind::User {
        let bm = qdb::list_bookmarked_banks_for_user(pool, me).await?;
        banks.extend(bm);
    }
    if call.params.get("inherited") == Some("1") && kind != BankCtxKind::User {
        let acct_id = if kind == BankCtxKind::Account {
            id
        } else {
            // Course's direct account id
            let crows = canvas_db::serializer_rows::courses(pool, &[id]).await?;
            crows.first().map(|c| c.account_id).unwrap_or(root_id)
        };
        let chain = qdb::account_chain_for_ip_filters(pool, acct_id).await?;
        let acct_ids: Vec<i64> = chain
            .into_iter()
            .map(|a| a.id)
            .filter(|&ancestor| !(kind == BankCtxKind::Account && ancestor == id))
            .collect();
        // Account#inherited_assessment_question_banks passes an empty
        // predicate to where when the root has no ancestors.
        let inherited = qdb::list_inherited_banks(pool, &acct_ids).await?;
        banks.extend(inherited);
    }

    // Deduplicate by id
    let mut seen = HashSet::new();
    banks.retain(|b| seen.insert(b.id));

    if call.params.get("managed") == Some("1") {
        // Filter to banks the user can manage (`read_question_banks && manage_assignments_edit`)
        let mut cache: std::collections::HashMap<(String, i64), bool> = std::collections::HashMap::new();
        cache.insert((kind.db_type().to_string(), id), can_update);
        let mut kept = Vec::with_capacity(banks.len());
        for b in banks {
            let can = match (b.context_type.as_deref(), b.context_id) {
                (Some(ct), Some(cid)) => {
                    let key = (ct.to_string(), cid);
                    if let Some(&v) = cache.get(&key) {
                        v
                    } else {
                        let k = match ct {
                            "Course" => Some(BankCtxKind::Course),
                            "Account" => Some(BankCtxKind::Account),
                            _ => None,
                        };
                        let v = match k {
                            Some(bk) => match resolve_bank_ctx(call, bk, &cid.to_string()).await? {
                                Ok(bc) => bc.can_update_bank(),
                                Err(_) => false,
                            },
                            None => false,
                        };
                        cache.insert(key, v);
                        v
                    }
                }
                _ => false,
            };
            if can {
                kept.push(b);
            }
        }
        banks = kept;
    }

    banks.sort_by(|a, b| {
        let ta = a.title.as_deref().unwrap_or("\u{ffff}").to_lowercase();
        let tb = b.title.as_deref().unwrap_or("\u{ffff}").to_lowercase();
        ta.cmp(&tb).then_with(|| a.id.cmp(&b.id))
    });

    Ok(banks)
}

fn bank_page_call(req: &Req) -> Call {
    Call {
        ctx: req.ctx.clone(),
        params: req.params.clone(),
        origin: req.base_url(),
        enc: api::Encoding::default(),
    }
}

async fn banks_index_json_action(
    call: Call,
    kind: BankCtxKind,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    // the router's 404 comes before `require_user`
    crate::api::format::segment(&raw_id)?;
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_bank_ctx(&call, kind, &raw_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    if kind != BankCtxKind::User && !ctx.read_question_banks {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let banks = index_banks(&call, kind, ctx.ctx_id, ctx.root_account_id, ctx.can_update_bank()).await?;
    let bank_ids: Vec<i64> = banks.iter().map(|b| b.id).collect();
    let counts = qdb::count_active_questions_by_bank_ids(pool, &bank_ids).await?;
    let course_ids: Vec<i64> = banks
        .iter()
        .filter(|b| b.context_type.as_deref() == Some("Course"))
        .filter_map(|b| b.context_id)
        .collect();
    let short_names = qdb::course_short_names(pool, &course_ids).await?;
    let account_ids: Vec<i64> = banks
        .iter()
        .filter(|b| b.context_type.as_deref() == Some("Account"))
        .filter_map(|b| b.context_id)
        .collect();
    let acct_short_names = qdb::account_short_names(pool, &account_ids).await?;

    let mut out = Vec::with_capacity(banks.len());
    for b in &banks {
        let sn = match (b.context_type.as_deref(), b.context_id) {
            (Some("Course"), Some(cid)) => short_names.get(&cid).map(String::as_str).unwrap_or(""),
            (Some("Account"), Some(aid)) => {
                acct_short_names.get(&aid).map(String::as_str).unwrap_or("")
            }
            _ => "",
        };
        let cnt = counts.get(&b.id).copied().unwrap_or(0);
        out.push(serialize_bank_json(b, Some(sn), Some(cnt)));
    }
    Ok(add_web_no_store(call.json(Value::Array(out))))
}

const BANK_HTML_RIGHTS: &[&'static str] = &[
    "read",
    "read_as_admin",
    "read_question_banks",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_files_add",
    "manage_files_edit",
    "manage_outcomes",
];

#[allow(clippy::too_many_arguments)]
fn render_bank_item_html(
    b: Option<&AssessmentQuestionBankRow>,
    ctx_url_prefix: &str,
    same_ctx: bool,
    bookmarked: bool,
    can_manage_any: bool,
    can_update: bool,
    can_delete: bool,
    q_count: i64,
    origin: &str,
    now: chrono::NaiveDateTime,
) -> String {
    let mut s = String::new();
    let id_str = b
        .map(|x| x.id.to_string())
        .unwrap_or_else(|| "%7B%7B%20id%20%7D%7D".into());
    let dom_id = b.map(|x| x.id.to_string()).unwrap_or_else(|| "blank".into());
    let title_raw = b
        .and_then(|x| x.title.as_deref())
        .unwrap_or("{{ title }}");
    let display_title = b
        .and_then(|x| x.title.as_deref())
        .unwrap_or("No Name");
    let title_esc = html_escape(title_raw);
    let display_esc = html_escape(display_title);
    let hidden_outer = if b.is_none() { "display: none;" } else { "" };

    let bank_url = format!("{origin}{ctx_url_prefix}/question_banks/{id_str}");
    let bm_url = format!("{origin}{ctx_url_prefix}/question_banks/{id_str}/bookmark");
    let unbm_url = format!("{bm_url}?unbookmark=1");
    let not_yet_bm = b.is_some() && !bookmarked;
    let bm_style = if !not_yet_bm { "display: none;" } else { "" };
    let unbm_style = if not_yet_bm { "display: none;" } else { "" };

    let _ = write!(
        s,
        r#"<div class="question_bank" id="question_bank_{dom_id}" style="{hidden_outer}">
  <div class="header clearfix">
    <div class="header_content">
      <a class="title" href="{bank_url}">{display_esc}</a>
    </div>
    <div class="links">
      <button href="{bm_url}" class="Button Button--icon-action bookmark_bank_link" title="Bookmark {title_esc}" style="{bm_style}"><span class="screenreader-only">Bookmark {title_esc}</span><i class="icon-bookmark" aria-hidden="true"></i></button>
      <button href="{unbm_url}" class="Button Button--icon-action bookmark_bank_link" title="Unbookmark {title_esc}" style="{unbm_style}"><span class="screenreader-only">Unbookmark {title_esc}</span><i class="icon-remove-bookmark" aria-hidden="true"></i></button>"#
    );

    if same_ctx && can_manage_any {
        let upd_style = if b.is_some() && !can_update {
            "display: none;"
        } else {
            ""
        };
        let del_style = if b.is_some() && !can_delete {
            "display: none;"
        } else {
            ""
        };
        let _ = write!(
            s,
            r#"
        <span style="{upd_style}">
          <button href="{bank_url}" class="Button Button--icon-action edit_bank_link" title="Edit {title_esc}"><span class="screenreader-only">Edit {title_esc}</span><i class="icon-edit" aria-hidden="true"></i></button>
        </span>
        <span style="{del_style}">
          <button href="{bank_url}" class="Button Button--icon-action delete_bank_link" title="Delete {title_esc}"><span class="screenreader-only">Delete {title_esc}</span><i class="icon-end" aria-hidden="true"></i></button>
        </span>"#
        );
    }

    let q_line = match b {
        None => "No Questions".to_string(),
        Some(_) if q_count == 1 => "1 Question".to_string(),
        Some(_) => format!("{q_count} Questions"),
    };
    let updated_str = b
        .map(|x| datetime_string_local(x.updated_at, now))
        .unwrap_or_else(|| "&nbsp;".to_string());

    let _ = write!(
        s,
        r#"
    </div>
    <div class="clear"></div>
  </div>
  <div class="content">
    <div>{q_line}</div>
    <div>Last Updated: <span class="last_updated_at">{updated_str}</span></div>
  </div>
</div>
"#
    );
    s
}

/// `question_banks#index` with the user as `@context`: their bookmarked banks,
/// each linking into its own context, with no add-bank form and an empty
/// right side.
async fn user_banks_index_html(req: Req, raw_id: &str, headers: &axum::http::HeaderMap) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let me = shell.user.id;
    let pool = req.ctx.app.db.default_pool();
    if parse_id(raw_id)? != Some(me) {
        let Some(uid) = crate::api::find::user_id(pool, shell.root.id, Some(me), raw_id).await? else {
            return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
                legacy_math: true,
                ..Default::default()
            }));
        };
        if uid != me {
            let user = canvas_db::users::profile(pool, uid).await?.ok_or(Fallback::NOT_FOUND)?;
            let scope = canvas_policy::enrollment_facts::GroupScope {
                users: vec![UserId(me), UserId(uid)], ..Default::default()
            };
            let call = bank_page_call(&req);
            let mut perm = crate::routes::users::Perm::load(&call, &scope).await?;
            let visible = perm.ask(|policy| {
                let target = &policy.facts.users[&UserId(uid)];
                policy.grants(target, Some(UserId(me)), "read")
                    || policy.grants(target, Some(UserId(me)), "read_as_admin")
            }).await?;
            let name = user.name.as_deref().filter(|_| visible);
            return crate::routes::groups_collab::pages::render_unauthorized_in_user_with_math(
                &req, &shell, headers, uid, name, None, true,
            ).await;
        }
    }
    shell.configure_dates()?;
    let banks = index_banks(&bank_page_call(&req), BankCtxKind::User, me, shell.root.id, false).await?;
    let bank_ids: Vec<i64> = banks.iter().map(|b| b.id).collect();
    let counts = qdb::count_active_questions_by_bank_ids(pool, &bank_ids).await?;
    let origin = &shell.base_url;
    let now = req.ctx.clock.now_naive();

    let mut body = String::new();
    body.push_str(
        r#"<style>
  .question_bank { padding-bottom: 10px; }
  .question_bank .header { padding: 3px 5px; font-size: 1.2em; font-weight: bold; }
  .question_bank .header .question_name { display: inline-block; }
  .question_bank .header_content { float: left; }
  .question_bank #edit_bank_form { float: left; }
  .question_bank .header .links { float: right; }
  .question_bank:hover .header .links { opacity: 1.0; }
  .question_bank .content { padding-left: 20px; font-size: 0.8em; }
</style>
"#,
    );
    body.push_str(r#"<div class="quiz-header"><h1>User Question Banks</h1></div>"#);
    body.push_str("<div id=\"questions\" class=\"question_editing brief\">\n");
    for b in &banks {
        let prefix = match (b.context_type.as_deref(), b.context_id) {
            (Some("Course"), Some(id)) => format!("/courses/{id}"),
            (Some("Account"), Some(id)) => format!("/accounts/{id}"),
            _ => continue,
        };
        let cnt = counts.get(&b.id).copied().unwrap_or(0);
        // (`context == @context` never holds: no edit or delete links)
        // (`context_url` paths: no host)
        body.push_str(&render_bank_item_html(Some(b), &prefix, false, true, false, false, false, cnt, "", now));
    }
    body.push_str("</div>");

    let page = Page {
        legacy_math: true,
        title: Some("Question Banks".into()),
        js_env_from_view: true,
        js_bundles: vec!["question_banks"],
        css_bundles: vec!["quizzes"],
        crumbs: vec![
            Crumb::link(shell.user.short_name().to_string(), format!("{origin}/about/{me}")),
            Crumb::link("Question Banks", format!("/users/{me}/question_banks")),
        ],
        active_tab: Some("question_banks".into()),
        context_asset: Some(format!("user_{me}")),
        context_in_env: true,
        content: body,
        right_side: Some(" ".into()),
        user_current_context: Some(json!({
            "id": me.to_string(),
            "name": shell.user.short_name(),
            "type": "User",
            "url": format!("{origin}/about/{me}"),
        })),
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

/// `require_context`'s `api_find(Course.active, ..)` or `api_find(Account.active, ..)`:
/// `None` is its `RecordNotFound`.
async fn bank_context_id(req: &Req, kind: BankCtxKind, raw: &str) -> Result<Option<i64>, Fallback> {
    match kind {
        BankCtxKind::Course => api::find::course_id_in(&req.ctx, raw).await,
        BankCtxKind::Account => api::find::account_id(&req.ctx, raw).await,
        BankCtxKind::User => unreachable!("user context is handled separately"),
    }
}

async fn banks_index_html_inner(
    req: Req,
    headers: axum::http::HeaderMap,
    kind: BankCtxKind,
    raw_id: String,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_id)?;
    if kind == BankCtxKind::User {
        return user_banks_index_html(req, &raw_id, &headers).await;
    }
    let ctx_id = bank_context_id(&req, kind, &raw_id).await?.ok_or_else(|| {
        Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            legacy_math: true,
            ..Default::default()
        })
    })?;

    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;

    let (can_read, can_create, can_update, can_delete, course_ctx, acct_ctx, header_title) =
        match kind {
            BankCtxKind::Course => {
                let ctx = CourseShell::load(&req, &shell, ctx_id, BANK_HTML_RIGHTS).await?;
                let r = ctx.can("read_question_banks");
                let c = r && ctx.can("manage_assignments_add");
                let u = r && ctx.can("manage_assignments_edit");
                let d = r && ctx.can("manage_assignments_delete");
                (r, c, u, d, Some(ctx), None, "Course Question Banks")
            }
            BankCtxKind::Account => {
                let ctx = AccountShell::load(&req, &shell, ctx_id, BANK_HTML_RIGHTS).await?;
                let r = ctx.can("read_question_banks");
                let c = r && ctx.can("manage_assignments_add");
                let u = r && ctx.can("manage_assignments_edit");
                let d = r && ctx.can("manage_assignments_delete");
                (r, c, u, d, None, Some(ctx), "Account Question Banks")
            }
            BankCtxKind::User => unreachable!(),
        };

    if !can_read {
        // `authorized_action(@context, @current_user, :read_question_banks)`
        let wrap: Box<dyn FnOnce(Page) -> Page + Send> = match (course_ctx, acct_ctx) {
            (Some(c), _) => Box::new(move |p| c.page(Page { legacy_math: true, js_env_from_view: true, ..p })),
            (None, Some(a)) => Box::new(move |p| a.page(Page { legacy_math: true, js_env_from_view: true, ..p })),
            (None, None) => unreachable!("kind is a Course or an Account, so one shell is set"),
        };
        let public = match kind {
            BankCtxKind::Course => {
                let env = canvas_db::page_env_store::course_env(pool, ctx_id).await?;
                env.filter(|e| e.is_public.unwrap_or(false)).map(|e| e.name.unwrap_or_default())
            }
            _ => None,
        };
        return crate::routes::groups_collab::pages::render_unauthorized_page(
            &req, &shell, &headers, wrap, public.as_deref(), None, false,
        )
        .await;
    }
    if let Some(ref c) = course_ctx {
        c.configure_dates(&shell)?;
    } else {
        shell.configure_dates()?;
    }

    let banks = index_banks(&bank_page_call(&req), kind, ctx_id, shell.root.id, can_update).await?;
    let bank_ids: Vec<i64> = banks.iter().map(|b| b.id).collect();
    let counts = qdb::count_active_questions_by_bank_ids(pool, &bank_ids).await?;
    let bookmarked_ids = qdb::user_bookmarked_bank_ids(pool, me, &bank_ids).await?;

    let prefix = kind.url_prefix(ctx_id);
    let origin = "";
    let can_manage_any = can_update || can_delete;

    let mut right = String::new();
    if can_create {
        right.push_str(
            r#"<button class="add_bank_link btn button-sidebar-wide"><i class="icon-add"></i> Add Question Bank</button>"#,
        );
    }
    let _ = write!(
        right,
        r#"<a href="{origin}/users/{me}/question_banks" class="btn button-sidebar-wide see_bookmarked_banks"><i class="icon-bookmark" role="presentation"></i> View Bookmarked Banks</a>"#
    );

    let mut body = String::new();
    body.push_str(
        r#"<style>
  .question_bank { padding-bottom: 10px; }
  .question_bank .header { padding: 3px 5px; font-size: 1.2em; font-weight: bold; }
  .question_bank .header .question_name { display: inline-block; }
  .question_bank .header_content { float: left; }
  .question_bank #edit_bank_form { float: left; }
  .question_bank .header .links { float: right; }
  .question_bank:hover .header .links { opacity: 1.0; }
  .question_bank .content { padding-left: 20px; font-size: 0.8em; }
</style>
"#,
    );
    let now = req.ctx.clock.now_naive();
    let _ = write!(body, r#"<div class="quiz-header"><h1>{header_title}</h1></div>"#);
    body.push_str(&render_bank_item_html(
        None,
        &prefix,
        true,
        false,
        can_manage_any,
        can_update,
        can_delete,
        0,
        origin,
        now,
    ));
    let csrf = if req.ctx.csrf.protect {
        format!("<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />", html_escape(&masked_csrf_token(&req)))
    } else {
        String::new()
    };
    let _ = write!(
        body,
        r#"<form id="edit_bank_form" style="display: none;" action="" accept-charset="UTF-8" method="post">
  <input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{csrf}
  <label for="assessment_question_bank_title">Bank Name:</label>
  <input class="bank_name_box" type="text" name="assessment_question_bank[title]" id="assessment_question_bank_title" />
</form>
<div id="bank_urls">
  <a href="{origin}{prefix}/question_banks" class="add_bank_url" style="display: none;">&nbsp;</a>
</div>
<div id="questions" class="question_editing brief">
"#
    );
    for b in &banks {
        let cnt = counts.get(&b.id).copied().unwrap_or(0);
        let bm = bookmarked_ids.contains(&b.id);
        let same = b.context_type.as_deref() == Some(kind.db_type()) && b.context_id == Some(ctx_id);
        let b_prefix = match (b.context_type.as_deref(), b.context_id) {
            (Some("Course"), Some(id)) => format!("/courses/{id}"),
            (Some("Account"), Some(id)) => format!("/accounts/{id}"),
            _ => prefix.clone(),
        };
        body.push_str(&render_bank_item_html(
            Some(b),
            &b_prefix,
            same,
            bm,
            can_manage_any,
            can_update,
            can_delete,
            cnt,
            origin,
            now,
        ));
    }
    body.push_str("</div>");

    let raw_page = Page {
        legacy_math: true,
        title: Some("Question Banks".into()),
        js_bundles: vec!["question_banks"],
        css_bundles: vec!["quizzes"],
        crumbs: vec![Crumb::link(
            "Question Banks",
            format!("{prefix}/question_banks"),
        )],
        active_tab: Some("question_banks".into()),
        context_in_env: true,
        // nothing calls `js_env` before the layout's head
        js_env_from_view: true,
        content: body,
        right_side: Some(right),
        ..Page::default()
    };

    let page = if let Some(ctx) = course_ctx {
        ctx.page(raw_page)
    } else if let Some(ctx) = acct_ctx {
        ctx.page(raw_page)
    } else {
        unreachable!("kind is a Course or an Account, so one shell is set");
    };
    page::render(&req, &shell, page).await
}

// ============================================================================
// GET /{courses,accounts}/{id}/question_banks/{question_bank_id} (`show` HTML)
// ============================================================================

pub async fn course_bank_show(
    State(app): State<AppState>,
    Path((course_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        bank_show_html_inner(req, headers, BankCtxKind::Course, course_id, bank_id)
    })
    .await
}

pub async fn account_bank_show(
    State(app): State<AppState>,
    Path((account_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        bank_show_html_inner(req, headers, BankCtxKind::Account, account_id, bank_id)
    })
    .await
}

/// `context.root_outcome_group` (find or create).
// write-safety: Rails' rerun finds the root outcome group
async fn find_or_create_root_outcome_group(
    req: &Req,
    ctx_type: &'static str,
    ctx_id: i64,
    ctx_name: &str,
    root_account_id: i64,
) -> Result<LearningOutcomeGroupRow, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    Ok(match ordb::find_root_outcome_group(pool, Some((ctx_type, ctx_id))).await? {
        Some(g) => g,
        // write-safety: Rails' rerun finds the root outcome group
        None => {
            orw::create_outcome_group(pool, Some((ctx_type, ctx_id)), None, ctx_name, None, None, root_account_id, req.ctx.clock.now_naive())
                .await?
        }
    })
}

/// `outcome_group_json(context.root_outcome_group, ...)`.
pub(super) async fn root_outcome_group_json(
    req: &Req,
    ctx_type: &'static str,
    ctx_id: i64,
    ctx_name: &str,
    root_account_id: i64,
    can_edit: bool,
) -> Result<Value, Fallback> {
    let group = find_or_create_root_outcome_group(req, ctx_type, ctx_id, ctx_name, root_account_id).await?;
    Ok(qb_outcome_group_json(&group, can_edit))
}

fn qb_outcome_group_json(group: &LearningOutcomeGroupRow, can_edit: bool) -> Value {
    let prefix = match (group.context_type.as_deref(), group.context_id) {
        (Some("Account"), Some(id)) => format!("/api/v1/accounts/{id}"),
        (Some("Course"), Some(id)) => format!("/api/v1/courses/{id}"),
        _ => "/api/v1/global".to_string(),
    };
    let mut h = Map::new();
    h.insert("id".into(), json!(group.id));
    h.insert("title".into(), Value::String(group.title.clone()));
    h.insert(
        "vendor_guid".into(),
        group
            .vendor_guid
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    h.insert(
        "url".into(),
        Value::String(format!("{prefix}/outcome_groups/{}", group.id)),
    );
    h.insert(
        "subgroups_url".into(),
        Value::String(format!("{prefix}/outcome_groups/{}/subgroups", group.id)),
    );
    h.insert(
        "outcomes_url".into(),
        Value::String(format!("{prefix}/outcome_groups/{}/outcomes", group.id)),
    );
    h.insert("can_edit".into(), json!(can_edit));
    h.insert(
        "import_url".into(),
        Value::String(format!("{prefix}/outcome_groups/{}/import", group.id)),
    );
    h.insert(
        "context_id".into(),
        group.context_id.map(|v| json!(v)).unwrap_or(Value::Null),
    );
    h.insert(
        "context_type".into(),
        group
            .context_type
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    h.insert(
        "description".into(),
        group
            .description
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    Value::Object(h)
}

fn qb_proficiency_json(ratings: &[OutcomeProficiencyRatingRow]) -> Value {
    let arr: Vec<Value> = ratings
        .iter()
        .map(|r| {
            let pts = if r.points.fract() == 0.0 {
                json!(r.points as i64)
            } else {
                json!(r.points)
            };
            json!({
                "description": r.description,
                "points": pts,
                "mastery": r.mastery,
                "color": r.color,
            })
        })
        .collect();
    json!({ "ratings": arr })
}

fn qb_calc_method_json(m: &OutcomeCalculationMethodRow) -> Value {
    json!({
        "id": m.id,
        "context_id": m.context_id,
        "context_type": m.context_type,
        "calculation_method": m.calculation_method,
        "calculation_int": m.calculation_int,
    })
}

fn render_bank_question_teaser_html(
    out: &mut String,
    _origin: &str,
    prefix: &str,
    bank_id: i64,
    aq: Option<(&AssessmentQuestionRow, &Value)>,
) {
    let id_attr = aq
        .map(|(a, _)| a.id.to_string())
        .unwrap_or_else(|| "blank".into());
    let url_id = aq
        .map(|(a, _)| a.id.to_string())
        .unwrap_or_else(|| "%7B%7B%20id%20%7D%7D".into());
    let hide_style = if aq.is_some() { "" } else { "display: none;" };
    let qname = aq
        .and_then(|(_, qd)| qd.get("question_name").and_then(Value::as_str))
        .unwrap_or("");
    let qtext = aq
        .and_then(|(_, qd)| qd.get("question_text").and_then(Value::as_str))
        .unwrap_or("");
    let aq_id_span = aq.map(|(a, _)| a.id.to_string()).unwrap_or_default();

    let _ = write!(
        out,
        "<div class=\"quiz_sortable question_holder question_teaser\" id=\"question_teaser_{id_attr}\" style=\"{hide_style}\">\n\
           <div class=\"display_question question\">\n"
    );
    render_move_handle(out);
    let _ = write!(
        out,
        "    <div class=\"header\">\n\
               <a href=\"#\" class=\"question_name question_teaser_link\" title=\"Click to show full question details\">{}</a>\n\
             </div>\n\
             <div class=\"links\">\n\
               <a href=\"#\" class=\"edit_teaser_link no-hover\" title=\"Edit this Question\"><img alt=\"Edit this Question\" src=\"{img_edit}\" /></a>\n\
               <a href=\"#\" class=\"delete_question_link no-hover\" title=\"Delete this Question\"><img alt=\"Delete this Question\" src=\"{img_delete}\" /></a>\n\
               <a href=\"{prefix}/question_banks/{bank_id}/assessment_questions/{url_id}\" class=\"update_question_url\" tabindex=\"-1\" aria-hidden=\"true\">&nbsp;</a>\n\
             </div>\n\
             <div class=\"text\">\n\
               <div class=\"teaser question_text user_content\">{qtext}</div>\n\
             </div>\n\
             <div class=\"bottom_links\">\n\
               <a href=\"#\" class=\"move_question_link\">move/copy question to another bank</a>\n\
               <span class=\"assessment_question_id id\" style=\"display: none;\">{aq_id_span}</span>\n\
             </div>\n\
             <div class=\"clear\"></div>\n\
           </div>\n\
         </div>\n",
        html_escape(qname),
        img_edit = super::show_page::image_url("edit.png"),
        img_delete = super::show_page::image_url("delete.png"),
    );
}

fn render_find_outcome_dialog(out: &mut String, prefix: &str) {
    let _ = write!(
        out,
        "<div id=\"find_outcome_criterion_dialog\" style=\"display: none;\" class=\"find_outcome\">\n\
           <div class=\"loading_message\" style=\"margin: 10px; text-align: center;\"></div>\n\
           <table style=\"border-collapse: collapse;\" class=\"outcomes_holder side_tabs_table\" style=\"display: none;\">\n\
             <tr>\n\
               <td class=\"left\">\n\
                 <ul class=\"outcomes_selects unstyled_list side_tabs\" style=\"max-height: 350px; width: 200px;\">\n\
                   <li class=\"outcomes_select blank\" style=\"display: none;\">\n\
                     <a href=\"#\">\n\
                       <span class=\"title\">&nbsp;</span>\n\
                       <span class=\"id\" style=\"display: none;\">&nbsp;</span>\n\
                     </a>\n\
                     <div class=\"display_name\" style=\"font-size: 0.8em;\">&nbsp;</div>\n\
                   </li>\n\
                 </ul>\n\
               </td>\n\
               <td class=\"right\">\n\
                 <div class=\"side_tabs_content outcomes_list\" style=\"max-height: 350px;\">\n\
                   <div class=\"outcome blank\" style=\"display: none; cursor: pointer;\" title=\"Select and Add Criterion\">\n\
                     <div class=\"learning_outcome_id\" style=\"display: none;\"></div>\n\
                     <div class=\"header short_description\" style=\"font-weight: bold; font-size: 1.2em;\"></div>\n\
                     <div class=\"body description\" style=\"margin: 10px 0; font-size: 0.8em;\"></div>\n\
                     <div class=\"button-container\">\n\
                       <button type=\"button\" class=\"btn select_outcome_link\" style=\"float: right; margin: 0 0.5em 0.5em 0.5em;\">Add Outcome</button>\n\
                       <div style=\"float: right; margin-top: 0.5em;\">\n\
                         <label for=\"outcome_question_bank_mastery\" class=\"mastery_level_text\">set mastery for any score at or above:</label>\n\
                         <input type=\"text\" class=\"mastery_level\" id=\"outcome_question_bank_mastery\" title=\"percent above which to set mastery\" style=\"width: 40px;\"/>%\n\
                       </div>\n\
                     </div>\n\
                   </div>\n\
                 </div>\n\
               </td>\n\
             </tr>\n\
           </table>\n\
           <a href=\"{prefix}/outcomes/list\" style=\"display: none;\" class=\"outcomes_list_url\">&nbsp;</a>\n\
         </div>\n"
    );
}

async fn bank_show_html_inner(
    req: Req,
    headers: axum::http::HeaderMap,
    kind: BankCtxKind,
    raw_ctx_id: String,
    raw_bank_id: String,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_ctx_id)?;
    let raw_bank_id = crate::api::format::html_id(&raw_bank_id, "question_banks#show non-html format suffix")?.to_string();
    let ctx_id = bank_context_id(&req, kind, &raw_ctx_id).await?.ok_or_else(|| {
        Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            legacy_math: true,
            ..Default::default()
        })
    })?;
    // `@context.assessment_question_banks.find(params[:id])`
    let bank_id = api::find::find_id(&raw_bank_id)?;

    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;

    let (
        can_read_ctx,
        can_add,
        can_edit,
        can_delete,
        can_manage_outcomes,
        can_upload_files,
        can_edit_files,
        read_as_admin,
        files_tab_enabled,
        ctx_name,
        account_id,
        root_account_id,
        course_ctx,
        acct_ctx,
    ) = match kind {
        BankCtxKind::Course => {
            let ctx = CourseShell::load(&req, &shell, ctx_id, BANK_HTML_RIGHTS).await?;
            let r = ctx.can("read_question_banks");
            let add = ctx.can("manage_assignments_add") || ctx.can("manage_assignments_edit");
            let edit = r && ctx.can("manage_assignments_edit");
            let del = r && ctx.can("manage_assignments_delete");
            let mo = ctx.can("manage_outcomes");
            let mf_add = ctx.can("manage_files_add");
            let mf_edit = ctx.can("manage_files_edit");
            let raa = ctx.can("read_as_admin");
            let ftab = ctx.tab_enabled(nav::TAB_FILES);
            let cname = ctx.course.name.clone().unwrap_or_else(|| "ROOT".into());
            let aid = ctx.course.account_id;
            let rid = ctx.course.root_account_id;
            (r, add, edit, del, mo, mf_add, mf_edit, raa, ftab, cname, aid, rid, Some(ctx), None)
        }
        BankCtxKind::Account => {
            let ctx = AccountShell::load(&req, &shell, ctx_id, BANK_HTML_RIGHTS).await?;
            let r = ctx.can("read_question_banks");
            let add = ctx.can("manage_assignments_add") || ctx.can("manage_assignments_edit");
            let edit = r && ctx.can("manage_assignments_edit");
            let del = r && ctx.can("manage_assignments_delete");
            let mo = ctx.can("manage_outcomes");
            let mf_add = ctx.can("manage_files_add");
            let mf_edit = ctx.can("manage_files_edit");
            let raa = ctx.can("read_as_admin");
            let aname = ctx.account.name.clone().unwrap_or_else(|| "ROOT".into());
            let aid = ctx.account.id;
            let rid = ctx
                .account
                .root_account_id
                .filter(|&id| id != 0)
                .unwrap_or(ctx.account.id);
            (r, add, edit, del, mo, mf_add, mf_edit, raa, true, aname, aid, rid, None, Some(ctx))
        }
        BankCtxKind::User => unreachable!("bank_context_id refuses a User context"),
    };

    let bank = match bank_id {
        Some(id) => qdb::find_assessment_question_bank(pool, id).await?,
        None => None,
    };
    // `RecordNotFound`: the 404 page in the context's layout
    // in `question_banks`, `use_new_math_equation_handling?` is false
    let not_found = || {
        Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            legacy_math: true,
            ..crate::page::error_pages::ErrorAt::new(kind.db_type(), ctx_id, None)
        })
    };
    let Some(bank) = bank.filter(|b| b.context_type.as_deref() == Some(kind.db_type()) && b.context_id == Some(ctx_id)) else {
        return Err(not_found());
    };
    let bank_id = bank.id;

    // the `js_env` calls (and `rce_js_env`) run before `authorized_action`
    let now = req.ctx.clock.now_naive();
    let root_group = find_or_create_root_outcome_group(&req, kind.db_type(), ctx_id, &ctx_name, root_account_id).await?;

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let root_t = Target::existing(&fenv, ContextRef::Account(root_account_id))
        .await?;
    let new_decaying = fenv
        .feature_enabled(&root_t, "outcomes_new_decaying_average_calculation")
        .await?;
    let mastery_scales = fenv
        .feature_enabled(&root_t, "account_level_mastery_scales")
        .await?;

    let prefix = kind.url_prefix(ctx_id);
    let mut env = Map::new();
    env.insert("CONTEXT_URL_ROOT".into(), Value::String(prefix.clone()));
    env.insert(
        "ROOT_OUTCOME_GROUP".into(),
        qb_outcome_group_json(&root_group, can_manage_outcomes),
    );
    env.insert(
        "OUTCOMES_NEW_DECAYING_AVERAGE_CALCULATION".into(),
        json!(new_decaying),
    );
    if mastery_scales {
        let chain = ordb::account_chain_ids(pool, account_id).await?;
        let mut prof_json = Value::Null;
        if kind == BankCtxKind::Course {
            if let Some(p) = ordb::find_outcome_proficiency(pool, "Course", ctx_id, true).await? {
                let ratings = ordb::proficiency_ratings(pool, p.id).await?;
                prof_json = qb_proficiency_json(&ratings);
            }
        }
        if prof_json.is_null() {
            for &aid in &chain {
                if let Some(p) = ordb::find_outcome_proficiency(pool, "Account", aid, true).await? {
                    let ratings = ordb::proficiency_ratings(pool, p.id).await?;
                    prof_json = qb_proficiency_json(&ratings);
                    break;
                }
            }
        }
        if prof_json.is_null() {
            let rid = chain.last().copied().unwrap_or(account_id);
            let (_, ratings) =
                orw::find_or_create_default_outcome_proficiency(pool, "Account", rid, rid, now)
                    .await?;
            prof_json = qb_proficiency_json(&ratings);
        }
        let mut calc_json = Value::Null;
        if kind == BankCtxKind::Course {
            if let Some(cm) = ordb::find_outcome_calculation_method(pool, "Course", ctx_id).await? {
                calc_json = qb_calc_method_json(&cm);
            }
        }
        if calc_json.is_null() {
            for &aid in &chain {
                if let Some(cm) = ordb::find_outcome_calculation_method(pool, "Account", aid).await?
                {
                    calc_json = qb_calc_method_json(&cm);
                    break;
                }
            }
        }
        if calc_json.is_null() {
            let rid = chain.last().copied().unwrap_or(account_id);
            let cm = orw::find_or_create_default_outcome_calculation_method(
                pool, "Account", rid, rid, now,
            )
            .await?;
            calc_json = qb_calc_method_json(&cm);
        }
        env.insert("ACCOUNT_LEVEL_MASTERY_SCALES".into(), json!(true));
        env.insert(
            "MASTERY_SCALE".into(),
            json!({
                "outcome_proficiency": prof_json,
                "outcome_calculation_method": calc_json,
            }),
        );
    }

    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: true,
            context: if kind == BankCtxKind::Course {
                RceContext::Course {
                    account_id,
                    can_upload_files,
                    can_edit_files,
                    read_as_admin,
                    files_tab_enabled,
                }
            } else {
                RceContext::Account {
                    account_id,
                    can_upload_files,
                    can_edit_files,
                }
            },
            account_chain: None,
        },
    )
    .await?;

    let bookmarked = qdb::user_has_bookmarked_bank(pool, bank.id, me).await?;
    if !can_read_ctx && !bookmarked {
        let wrap: Box<dyn FnOnce(Page) -> Page + Send> = match (course_ctx, acct_ctx) {
            (Some(c), _) => Box::new(move |p| c.page(Page { legacy_math: true, env, ..p })),
            (None, Some(a)) => Box::new(move |p| a.page(Page { legacy_math: true, env, ..p })),
            (None, None) => unreachable!("kind is a Course or an Account, so one shell is set"),
        };
        let public = match kind {
            BankCtxKind::Course => {
                let env = canvas_db::page_env_store::course_env(pool, ctx_id).await?;
                env.filter(|e| e.is_public.unwrap_or(false)).map(|e| e.name.unwrap_or_default())
            }
            _ => None,
        };
        return crate::routes::groups_collab::pages::render_unauthorized_page(
            &req, &shell, &headers, wrap, public.as_deref(), None, false,
        )
        .await;
    }

    let mut all_aqs = qdb::list_active_assessment_questions(pool, bank.id).await?;
    let mut math_changes = Vec::new();
    if can_edit && req.params.get("fixup_quiz_math_questions") == Some("1") {
        for aq in &mut all_aqs {
            if let Some(yaml) = super::math::fix(aq.question_data.as_deref(), None) {
                math_changes.push((aq.id, yaml.clone()));
                aq.question_data = Some(yaml);
            }
        }
    }
    let total_pages = if all_aqs.is_empty() {
        1
    } else {
        all_aqs.len().div_ceil(50)
    };
    let page_aqs: Vec<&AssessmentQuestionRow> = all_aqs.iter().take(50).collect();

    let ureq = crate::user_content::Req {
        ctx: &req.ctx,
        origin: &shell.base_url,
        no_verifiers: req.params.get("no_verifiers").is_some(),
    };
    let is_public = match kind {
        BankCtxKind::Course => canvas_db::page_env_store::course_env(pool, ctx_id)
            .await?
            .and_then(|e| e.is_public)
            .unwrap_or(false),
        _ => false,
    };
    let ctx_type = match kind {
        BankCtxKind::Course => "Course",
        BankCtxKind::Account => "Account",
        BankCtxKind::User => "User",
    };
    let mut decoded_aqs: Vec<(&AssessmentQuestionRow, Value)> = Vec::with_capacity(page_aqs.len());
    for aq in page_aqs {
        let mut qd = decode_yaml_json(aq.question_data.as_deref())?.unwrap_or_else(|| json!({}));
        let loc = format!("assessment_question_{}", aq.id);
        super::edit_page::rewrite_question_display_html(&ureq, ctx_type, ctx_id, Some(me), is_public, &loc, &mut qd).await?;
        decoded_aqs.push((aq, qd));
    }

    let mut alignments = qdb::list_bank_outcome_alignments(pool, bank.id).await?;
    alignments.sort_by(|a, b| {
        a.short_description
            .to_lowercase()
            .cmp(&b.short_description.to_lowercase())
            .then_with(|| a.learning_outcome_id.cmp(&b.learning_outcome_id))
    });


    // Right sidebar HTML (`provide :right_side`)
    let mut right = String::with_capacity(2048);
    right.push_str("<div class=\"rs-margin-bottom\">\n");
    if can_add {
        right.push_str(
            "  <button class=\"add_question_link btn button-sidebar-wide\"><i class=\"icon-add\"></i> Add a Question</button>\n",
        );
    }
    if can_edit {
        let _ = write!(
            right,
            "  <a href=\"{prefix}/question_banks/{bank_id}\" class=\"btn button-sidebar-wide edit_bank_link\"><i class=\"icon-edit\"></i> Edit Bank Details</a>\n\
               <button type=\"button\" class=\"btn button-sidebar-wide move_questions_link\"><i class=\"icon-arrow-right\" role=\"presentation\"></i> Move Multiple Questions</button>\n"
        );
    }
    if can_delete {
        let _ = write!(
            right,
            "  <a href=\"{prefix}/question_banks/{bank_id}\" class=\"btn button-sidebar-wide delete_bank_link\"><i class=\"icon-end\" role=\"presentation\"></i> Delete Bank</a>\n"
        );
    }
    if !bookmarked {
        let _ = write!(
            right,
            "  <a href=\"{prefix}/question_banks/{bank_id}/bookmark\" class=\"btn button-sidebar-wide bookmark_bank_link\"><i class=\"icon-bookmark\" role=\"presentation\"></i> <span class=\"message\">Bookmark this Bank</span></a>\n"
        );
    } else {
        right.push_str(
            "  <button class=\"btn button-sidebar-wide disabled\" disabled=\"true\"><i class=\"icon-bookmark\" role=\"presentation\"></i>Already Bookmarked</button>\n",
        );
    }
    right.push_str(
        "</div>\n<h2 id=\"aligned_outcomes\">Aligned Outcomes</h2>\n<div class=\"rs-margin-bottom\">\n  <ul class=\"unstyled_list\" id=\"aligned_outcomes_list\">\n",
    );
    for al in &alignments {
        let pct = al.mastery_score.unwrap_or(0.0) * 100.0;
        let _ = write!(
            right,
            "    <li class=\"outcome\" data-id=\"{}\">\n\
                   <span class=\"short_description\">{}</span>\n\
                   <button type=\"button\" class=\"delete_outcome_link Button--link\"><i class=\"icon-end\"></i></button>\n\
                   <span class=\"clear\"></span>\n\
                   <span class=\"content\">mastery at <span class=\"mastery_threshold\">{pct}</span>%</span>\n\
                 </li>\n",
            al.learning_outcome_id,
            html_escape(&al.short_description)
        );
    }
    right.push_str(
        "    <li class=\"blank outcome\" style=\"display: none;\">\n\
               <span class=\"short_description\">&nbsp;</span>\n\
               <button type=\"button\" class=\"delete_outcome_link Button--link\"><i class=\"icon-end\"></i></button>\n\
               <span class=\"clear\"></span>\n\
               <span class=\"content\">mastery at <span class=\"mastery_threshold\">&nbsp;</span>%</span>\n\
             </li>\n\
           </ul>\n\
           <button type=\"button\" class=\"btn button-sidebar-wide add_outcome_link\"><i class=\"icon-paperclip\"></i> <span class=\"add_outcome_text\">Align Outcome</span></button>\n\
         </div>\n",
    );
    render_find_outcome_dialog(&mut right, &prefix);

    // Main content HTML (`question_banks/show.html.erb`)
    let bank_title = bank.title.as_deref().unwrap_or("");
    let bank_title_esc = html_escape(bank_title);
    let csrf_input = if req.ctx.csrf.protect {
        format!(
            "<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />\n",
            html_escape(&masked_csrf_token(&req))
        )
    } else {
        String::new()
    };
    let can_manage = can_edit;
    let uneditable_cls = if can_manage { "" } else { "uneditable" };
    let multi_page = total_pages > 1;
    let details_hide = if multi_page { "display: none;" } else { "" };
    let details_chk = if multi_page { "checked" } else { "" };

    let mut body = String::with_capacity(16384);
    let _ = write!(
        body,
        "<div class=\"quiz-header\">\n\
           <form class=\"edit_assessment_question_bank\" id=\"edit_bank_form\" action=\"{prefix}/question_banks/{bank_id}\" accept-charset=\"UTF-8\" method=\"post\">\n\
             <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\n\
             <input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" />\n\
             {csrf_input}\
             <div class=\"displaying\">\n\
               <h1>{bank_title_esc}</h1>\n\
             </div>\n\
             <div class=\"editing\" style=\"display: none;\">\n\
               <b><label for=\"assessment_question_bank_title\">Bank Name</label></b>\n\
               <input class=\"bank_name_box\" type=\"text\" value=\"{bank_title_esc}\" name=\"assessment_question_bank[title]\" id=\"assessment_question_bank_title\" />\n\
             </div>\n\
           </form>\n\
           <p>Remember, changes to question templates won&#39;t automatically update quizzes that are already using those questions.</p>\n\
           <div style=\"margin-bottom: 5px; {details_hide}\">\n\
             <input type=\"checkbox\" id=\"show_question_details\" {details_chk} /><label for=\"show_question_details\"> Show Question Details</label>\n\
           </div>\n\
           <div id=\"bank_urls\" style=\"display: none;\">\n\
             <a href=\"{prefix}/question_banks/{bank_id}/questions?page=%7B%7B+page+%7D%7D\" class=\"more_questions_url\">&nbsp;</a>\n\
             <a href=\"{prefix}/question_banks/{bank_id}/assessment_questions\" class=\"add_question_url\">&nbsp;</a>\n\
             <a href=\"{prefix}/question_banks/{bank_id}/move_questions\" class=\"move_questions_url\">&nbsp;</a>\n\
             <a href=\"{prefix}/question_banks\" class=\"assessment_question_banks_url\">&nbsp;</a>\n\
             <a href=\"{prefix}/question_banks?managed=1\" class=\"managed_banks_url\">&nbsp;</a>\n\
             <a href=\"{prefix}/question_banks/{bank_id}/reorder\" class=\"reorder_questions_url\" style=\"display: none;\">&nbsp;</a>\n\
             <span class=\"current_question_bank_id\">{bank_id}</span>\n\
           </div>\n\
         </div>\n\
         <div id=\"questions\" class=\"{uneditable_cls} question_editing brief question_bank show_correct_answers mathjax_ignore\">\n"
    );
    if !multi_page {
        for (aq, qd) in &decoded_aqs {
            render_display_question_for_bank(&mut body, &prefix, bank.id, Some((aq.id, qd)));
        }
    } else {
        for (aq, qd) in &decoded_aqs {
            render_bank_question_teaser_html(&mut body, "", &prefix, bank.id, Some((aq, qd)));
        }
    }
    body.push_str("</div>\n");
    if multi_page {
        let _ = write!(
            body,
            "<div id=\"more_questions\" data-current-page=\"1\" data-total-pages=\"{total_pages}\" style=\"font-size: 1.2em; font-weight: bold; text-align: center;\">\n\
               <a href=\"{prefix}/question_banks/{bank_id}/questions?page=%7B%7B+page+%7D%7D\" class=\"more_questions_link\">more questions</a>\n\
             </div>\n"
        );
    }

    render_bank_question_teaser_html(&mut body, "", &prefix, bank.id, None);
    body.push_str(&render_bank_item_html(
        None,
        &prefix,
        true,
        false,
        can_edit || can_delete,
        can_edit,
        can_delete,
        0,
        "",
        now,
    ));
    render_display_question_for_bank(&mut body, &prefix, bank.id, None);
    render_display_answer(&mut body, None, None, "", "", false);
    render_form_answer_template(&mut body);
    render_form_question_template(&mut body, super::edit_page::Locks::default(), "");
    let _ = write!(
        body,
        "<span class=\"question_bank_id\" style=\"display: none;\">{bank_id}</span>\n\
         <div style=\"display: none;\">\n\
           <div id=\"move_question_dialog\">\n\
             <input type=\"hidden\" name=\"multiple_questions\" class=\"multiple_questions\" value=\"0\"/>\n\
             <div style=\"font-weight: bold;\">Move/Copy <span class=\"question_name\">&nbsp;</span></div>\n\
             <div class=\"question_text\"></div>\n\
             <ul class=\"unstyled_list questions\" style=\"display: none;\">\n\
               <li class=\"list_question blank\" style=\"display: none;\">\n\
                 <input type=\"checkbox\" id=\"list_question\" class=\"list_question_checkbox\"/>\n\
                 <label for=\"list_question\" class=\"list_question_name\"></label>\n\
                 <div class=\"list_question_text\"></div>\n\
               </li>\n\
             </ul>\n\
             <div style=\"margin-top: 10px;\">Select the destination question bank for this question:</div>\n\
             <ul class=\"unstyled_list banks\">\n\
               <li class=\"message\">Loading banks...</li>\n\
               <li class=\"bank blank\" style=\"display: none;\">\n\
                 <input type=\"radio\" class=\"bank_radio\" name=\"assessment_question_bank_id\" value=\"new\" id=\"bank_new\"/>\n\
                 <label for=\"bank_new\" class=\"bank_label\">\n\
                   <span class=\"bank_name\">[ New Question Bank ]</span>\n\
                   <span class=\"context_name\">&nbsp;</span>\n\
                 </label>\n\
                 <div class=\"clear\"></div>\n\
               </li>\n\
             </ul>\n\
             <div class=\"new_question_bank_name\" style=\"display: none;\">\n\
               <label for=\"new_question_bank_name\">New Bank Name:</label>\n\
               <input type=\"text\" name=\"assessment_question_bank_name\" value=\"\" id=\"new_question_bank_name\">\n\
             </div>\n\
             <div class=\"copy_option\">\n\
               <input type=\"checkbox\" name=\"copy\" id=\"copy_question\" value=\"1\" checked />\n\
               <label for=\"copy_question\">Keep a copy in this question bank as well</label>\n\
             </div>\n\
             <div class=\"move_question_dialog_actions\">\n\
               <button type=\"button\" class=\"Button cancel_button\">Cancel</button>\n\
               <button type=\"button\" class=\"Button Button--primary submit_button\">Move/Copy Question</button>\n\
             </div>\n\
           </div>\n\
         </div>\n\
         <div id=\"assessment_question_bank_id\" style=\"display: none;\">{bank_id}</div>\n"
    );
    render_equations_help(&mut body);

    let raw_page = Page {
        legacy_math: true,
        title: Some(bank_title.to_string()),
        js_bundles: vec!["quizzes", "question_bank"],
        css_bundles: vec![
            "quizzes",
            "learning_outcomes",
            "tinymce",
            "question_bank",
            "aligned_outcomes",
            "side_tabs_table",
        ],
        env,
        crumbs: vec![
            Crumb::link("Question Banks", format!("{prefix}/question_banks")),
            Crumb::text(bank_title.to_string()),
        ],
        active_tab: None,
        context_in_env: true,
        content: body,
        right_side: Some(right),
        ..Page::default()
    };

    let page = if let Some(ctx) = course_ctx {
        ctx.page(raw_page)
    } else if let Some(ctx) = acct_ctx {
        ctx.page(raw_page)
    } else {
        unreachable!("kind is a Course or an Account, so one shell is set");
    };
    let response = page::render(&req, &shell, page).await?;
    super::math::save(pool, math_changes, qdb::MathTarget::Bank(bank.id), req.ctx.clock.now_naive()).await;
    Ok(response)
}

// ============================================================================
// GET /{courses,accounts}/{id}/question_banks/{bank_id}/questions
// ============================================================================

pub async fn course_bank_questions(
    State(app): State<AppState>,
    Path((course_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve(app, req, move |call| {
        bank_questions_action(call, xhr, BankCtxKind::Course, course_id, bank_id, lang)
    })
    .await
}

pub async fn account_bank_questions(
    State(app): State<AppState>,
    Path((account_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve(app, req, move |call| {
        bank_questions_action(call, xhr, BankCtxKind::Account, account_id, bank_id, lang)
    })
    .await
}

async fn bank_questions_action(
    call: Call,
    xhr: bool,
    kind: BankCtxKind,
    raw_ctx_id: String,
    raw_bank_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_bank_ctx(&call, kind, &raw_ctx_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    let Some(bank_id) = parse_id(&raw_bank_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    // `find_bank`: the context's or the user's active bank, `:read` on it; else,
    // with `inherited=1`, `:read_question_banks` and any bank of the account
    // chain. No bank means no render: Rails' implicit `head :no_content`.
    let found = qdb::find_assessment_question_bank(pool, bank_id).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap_or(0);
    let mut own = None;
    if let Some(b) = found.as_ref().filter(|b| b.workflow_state != "deleted") {
        let same_ctx = b.context_type.as_deref() == Some(ctx.ctx_type) && b.context_id == Some(ctx.ctx_id);
        // the bank policy's `:read` takes a bookmark from any context
        let bookmarked = qdb::user_has_bookmarked_bank(pool, b.id, me).await?;
        if same_ctx || bookmarked {
            own = Some((b.clone(), bookmarked));
        }
    }
    let bank = if let Some((b, bookmarked)) = own {
        if !ctx.can_read_bank(bookmarked) {
            return Ok(unauthorized(&call));
        }
        b
    } else if call.params.get("inherited") == Some("1") {
        if !ctx.read_question_banks {
            return Ok(unauthorized(&call));
        }
        let acct_id = if kind == BankCtxKind::Account {
            ctx.ctx_id
        } else {
            let crows = canvas_db::serializer_rows::courses(pool, &[ctx.ctx_id]).await?;
            crows.first().map(|c| c.account_id).unwrap_or(ctx.root_account_id)
        };
        // an account leaves itself out of its own chain
        let chain: Vec<i64> = qdb::account_chain_for_ip_filters(pool, acct_id)
            .await?
            .iter()
            .map(|a| a.id)
            .filter(|id| !(kind == BankCtxKind::Account && *id == ctx.ctx_id))
            .collect();
        // a root account's chain is empty: `where("")` matches any bank
        let inherited = found.filter(|b| {
            chain.is_empty()
                || (b.context_type.as_deref() == Some("Account") && b.context_id.is_some_and(|cid| chain.contains(&cid)))
        });
        match inherited {
            Some(b) => b,
            None => return Ok(StatusCode::NO_CONTENT.into_response()),
        }
    } else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };

    let all_aqs = qdb::list_active_assessment_questions(pool, bank.id).await?;
    let per_page = call
        .params
        .get("per_page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(50)
        .clamp(1, 100);
    let total_pages = if all_aqs.is_empty() {
        1
    } else {
        all_aqs.len().div_ceil(per_page)
    };
    let page_num = call
        .params
        .get("page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let start = (page_num - 1).saturating_mul(per_page);
    let slice = if start < all_aqs.len() {
        &all_aqs[start..(start + per_page).min(all_aqs.len())]
    } else {
        &[]
    };

    let mut q_json = Vec::with_capacity(slice.len());
    for aq in slice {
        q_json.push(serialize_aq_json(
            aq,
            bank.context_type.as_deref(),
            bank.context_id,
        )?);
    }

    let base_url = format!(
        "{}{}/question_banks/{}/questions",
        call.origin,
        kind.url_prefix(ctx.ctx_id),
        bank.id
    );
    let api_page = ApiPage {
        current: page_num as i128,
        per_page: per_page as i64,
        total: all_aqs.len() as i64,
    };
    let res = call.json(json!({
        "pages": total_pages,
        "questions": q_json,
    }));
    let link = api_page.link_header(&base_url, &call.params);
    let res = api::with_link(res, &link);
    // `cache_buster` skips an XHR
    Ok(if xhr { res } else { add_web_no_store(res) })
}

// ============================================================================
// POST /{courses,accounts}/{id}/question_banks (`create`)
// ============================================================================

pub async fn course_banks_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = req
        .headers()
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| {
        banks_create_action(call, BankCtxKind::Course, course_id, lang, accept, is_xhr, headers)
    })
    .await
}

pub async fn account_banks_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = req
        .headers()
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| {
        banks_create_action(call, BankCtxKind::Account, account_id, lang, accept, is_xhr, headers)
    })
    .await
}

async fn parse_bank_alignments(
    pool: &canvas_db::PgPool, ctx: &BankCtxPerms,
    h: &indexmap::IndexMap<String, Param>,
) -> Result<Option<Vec<(i64, Option<Option<f64>>)>>, Fallback> {
    match h.get("alignments") {
        None => Ok(None),
        Some(Param::Str(s)) if s.is_empty() => Ok(Some(Vec::new())),
        Some(Param::List(a)) if a.is_empty() => Ok(Some(Vec::new())),
        Some(Param::Hash(m)) => {
            let keys: Vec<_> = m.keys().map(|k| api::paginate::ruby_to_i(k)).collect();
            let linked = qdb::linked_outcome_ids(pool, ctx.ctx_type, ctx.ctx_id, &keys).await?;
            let mut out = Vec::with_capacity(linked.len());
            for (k, v) in m {
                let oid = api::paginate::ruby_to_i(k);
                if !linked.contains(&oid) {
                    continue;
                }
                let score = match v {
                    Param::Str(s) | Param::Num(s) if s.trim().is_empty() => Some(None),
                    Param::Str(s) | Param::Num(s) => {
                        Some(Some(super::score_updates::ruby_to_f(s)))
                    }
                    Param::Bool(true) => Some(Some(1.0)),
                    Param::Null | Param::Bool(false) => None,
                    Param::List(a) if a.is_empty() => Some(None),
                    Param::Hash(h) if h.is_empty() => Some(None),
                    Param::List(_) | Param::Hash(_) => {
                        let class = if matches!(v, Param::List(_)) { "Array" } else { "ActiveSupport::HashWithIndifferentAccess" };
                        let message = format!("undefined method 'to_f' for an instance of {class}");
                        crate::after_write::note_page(Page { legacy_math: true, ..Page::default() });
                        return Err(Fallback::raised("NoMethodError", format!("{message} caused by {message}")));
                    }
                };
                out.push((oid, score));
            }
            Ok(Some(out))
        }
        Some(other) => Err(Fallback::no_method_on("keys", other)),
    }
}

async fn banks_create_action(
    call: Call,
    kind: BankCtxKind,
    raw_ctx_id: String,
    lang: Option<String>,
    accept: Option<String>,
    is_xhr: bool,
    headers: axum::http::HeaderMap,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_bank_ctx(&call, kind, &raw_ctx_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    if !ctx.can_create_bank() {
        return Ok(unauthorized(&call));
    }

    let h = match call.params.value("assessment_question_bank") {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => return Err(Fallback::PARAMETER_MISSING),
        Some(Param::Str(s)) if s.is_empty() => return Err(Fallback::PARAMETER_MISSING),
        Some(other) => return Err(Fallback::no_method_on("permit", other)),
    };
    let alignments = parse_bank_alignments(call.ctx.app.db.default_pool(), &ctx, h).await?;
    let raw_title = h.get("title").and_then(|p| match p {
        Param::Str(s) | Param::Num(s) => Some(s.clone()),
        _ => None,
    });
    let title = match raw_title.as_deref().map(str::trim) {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => format!("No Name - {}", ctx.ctx_name),
    };
    if title.chars().count() > 255 {
        if wants_json_parts(accept.as_deref(), is_xhr) {
            return Ok(add_web_no_store(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "title": ["is too long (maximum is 255 characters)"] }),
            )));
        }
        let key = &call.ctx.app.cookie_key;
        let sess = crate::routes::auth::session_cookie::SessionHash::from_headers(
            key,
            &headers,
            call.ctx.clock.now().timestamp(),
        );
        let loc = format!("{}{}/question_banks", call.origin, kind.url_prefix(ctx.ctx_id));
        return super::submit::redirect_with_flash(
            &call,
            sess,
            &loc,
            &[("error", "Question bank failed to create.")],
        );
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap_or(0);
    let bank = qdb::insert_assessment_question_bank(
        pool,
        ctx.ctx_type,
        ctx.ctx_id,
        &title,
        ctx.root_account_id,
        now,
    )
    .await?;
    if let Some(aligns) = &alignments {
        for (oid, score) in aligns {
            qdb::align_outcome_to_bank(
                pool, bank.id, &title, ctx.ctx_type, ctx.ctx_id, bank.root_account_id, *oid, *score, now,
            ).await?;
        }
    }
    qdb::bookmark_bank_for_user(pool, bank.id, me, now).await?;

    if wants_json_parts(accept.as_deref(), is_xhr) {
        Ok(add_web_no_store(call.json(serialize_bank_json(&bank, None, None))))
    } else {
        let loc = format!("{}{}/question_banks", call.origin, kind.url_prefix(ctx.ctx_id));
        Ok(redirect::found(&loc))
    }
}

// ============================================================================
// PUT/DELETE/POST /{courses,accounts}/{id}/question_banks/{bank_id}
// ============================================================================

pub async fn course_bank_put(
    State(app): State<AppState>,
    Path((course_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bank_update_action(call, BankCtxKind::Course, course_id, bank_id, lang)
    })
    .await
}

pub async fn account_bank_put(
    State(app): State<AppState>,
    Path((account_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bank_update_action(call, BankCtxKind::Account, account_id, bank_id, lang)
    })
    .await
}

pub async fn course_bank_delete(
    State(app): State<AppState>,
    Path((course_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bank_destroy_action(call, BankCtxKind::Course, course_id, bank_id, lang)
    })
    .await
}

pub async fn account_bank_delete(
    State(app): State<AppState>,
    Path((account_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bank_destroy_action(call, BankCtxKind::Account, account_id, bank_id, lang)
    })
    .await
}

fn is_form_content_type(req: &Request) -> bool {
    req.headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.starts_with("application/x-www-form-urlencoded")
                || ct.starts_with("multipart/form-data")
        })
}

pub async fn course_bank_post_item(
    State(app): State<AppState>,
    Path((course_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let form = is_form_content_type(&req);
    api::serve_json(app, req, move |call| async move {
        if !form {
            return Err(Fallback::NO_ROUTE);
        }
        match call.params.get("_method").unwrap_or("").to_ascii_lowercase().as_str() {
            "delete" => bank_destroy_action(call, BankCtxKind::Course, course_id, bank_id, lang).await,
            "put" | "patch" => bank_update_action(call, BankCtxKind::Course, course_id, bank_id, lang).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

pub async fn account_bank_post_item(
    State(app): State<AppState>,
    Path((account_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let form = is_form_content_type(&req);
    api::serve_json(app, req, move |call| async move {
        if !form {
            return Err(Fallback::NO_ROUTE);
        }
        match call.params.get("_method").unwrap_or("").to_ascii_lowercase().as_str() {
            "delete" => bank_destroy_action(call, BankCtxKind::Account, account_id, bank_id, lang).await,
            "put" | "patch" => bank_update_action(call, BankCtxKind::Account, account_id, bank_id, lang).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

async fn bank_update_action(
    call: Call,
    kind: BankCtxKind,
    raw_ctx_id: String,
    raw_bank_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_bank_ctx(&call, kind, &raw_ctx_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    let Some(bank_id) = parse_id(&raw_bank_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(bank) = qdb::find_assessment_question_bank(pool, bank_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if bank.context_type.as_deref() != Some(ctx.ctx_type) || bank.context_id != Some(ctx.ctx_id) {
        return Ok(call.error(ApiError::NotFound));
    }
    if !ctx.can_update_bank() {
        return Ok(unauthorized(&call));
    }

    let h = match call.params.value("assessment_question_bank") {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => return Err(Fallback::PARAMETER_MISSING),
        Some(Param::Str(s)) if s.is_empty() => return Err(Fallback::PARAMETER_MISSING),
        Some(other) => return Err(Fallback::no_method_on("permit", other)),
    };
    let raw_title = h.get("title").and_then(|p| match p {
        Param::Str(s) | Param::Num(s) => Some(s.clone()),
        _ => None,
    });
    let new_title = match raw_title.as_deref().map(str::trim) {
        Some(t) if !t.is_empty() => t.to_string(),
        Some(_) => format!("No Name - {}", ctx.ctx_name),
        None => bank.title.clone().unwrap_or_else(|| format!("No Name - {}", ctx.ctx_name)),
    };
    let alignments = parse_bank_alignments(call.ctx.app.db.default_pool(), &ctx, h).await?;

    let now = call.ctx.clock.now_naive();
    if let Some(aligns) = &alignments {
        // `alignments=` runs when `update` assigns it, before the save
        let linked: Vec<i64> = aligns.iter().map(|(o, _)| *o).collect();
        qdb::delete_bank_alignments_except(pool, bank.id, &linked).await?;
        for (oid, score) in aligns {
            qdb::align_outcome_to_bank(
                pool, bank.id, &new_title, ctx.ctx_type, ctx.ctx_id, bank.root_account_id, *oid, *score, now,
            ).await?;
        }
    }
    if new_title.chars().count() > 255 {
        return Ok(add_web_no_store(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "title": ["is too long (maximum is 255 characters)"] }),
        )));
    }
    if Some(new_title.as_str()) != bank.title.as_deref() {
        let bank_mid = canvas_db::master_courses::content_migration_id(
            pool,
            "AssessmentQuestionBank",
            bank.id,
        )
        .await?;
        if let Some(msg) = crate::master_courses::check_child_write_restrictions(
            pool,
            bank_mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::AssessmentQuestionBank,
            &["title"],
        )
        .await?
        {
            return Ok(add_web_no_store(call.enc.render(
                StatusCode::BAD_REQUEST,
                crate::master_courses::locked_error_active_model_json(&msg),
            )));
        }
        qdb::update_assessment_question_bank_title(pool, bank.id, &new_title, now).await?;
        crate::master_courses::mark_downstream_if_child(
            pool,
            "AssessmentQuestionBank",
            bank.id,
            bank_mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::AssessmentQuestionBank,
            &["title"],
            false,
            now,
        )
        .await?;
    }
    // `@bank.reload` and `as_json(include: { learning_outcome_alignments: { include: :learning_outcome } })`
    let body = bank_json_with_alignments(pool, bank.id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(add_web_no_store(call.json(body)))
}

/// `as_json` timestamps: whole seconds, UTC `Z`.
fn rails_json_times(v: &mut Value) {
    match v {
        Value::String(s) => {
            let b = s.as_bytes();
            if s.len() >= 19 && b[4] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':'
                && s[..19].bytes().enumerate().all(|(i, c)| matches!(i, 4 | 7 | 10 | 13 | 16) || c.is_ascii_digit())
                && (s.len() == 19 || b[19] == b'.')
            {
                *s = format!("{}Z", &s[..19]);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(rails_json_times),
        Value::Object(m) => m.values_mut().for_each(rails_json_times),
        _ => {}
    }
}

/// `AssessmentQuestionBank#as_json(include: { learning_outcome_alignments: { include: { learning_outcome: { include_root: false } } } })`.
async fn bank_json_with_alignments(pool: &canvas_db::PgPool, bank_id: i64) -> Result<Value, Fallback> {
    async fn rows(pool: &canvas_db::PgPool, table: &str, w: &str, order: &str, ids: &[i64]) -> Result<Vec<Value>, Fallback> {
        qdb::rows_as_json(pool, table, w, order, ids)
            .await?
            .iter()
            .map(|r| Ok(serde_json::from_str(r).expect("row_to_json gives valid JSON")))
            .collect()
    }
    let mut bank = rows(pool, "assessment_question_banks", "t.id = ANY($1)", "", &[bank_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;
    let tags = rows(
        pool,
        "content_tags",
        "t.content_id = ($1)[1] AND t.content_type = 'AssessmentQuestionBank' \
         AND (t.tag_type = 'learning_outcome' AND t.workflow_state <> 'deleted')",
        // (the `has_many` scope has no order: rows come back in whatever order the
        // plan reads them, as in Rails)
        "",
        &[bank_id],
    )
    .await?;
    let outcome_ids: Vec<i64> = tags.iter().filter_map(|t| t.get("learning_outcome_id").and_then(Value::as_i64)).collect();
    let outcomes = rows(pool, "learning_outcomes", "t.id = ANY($1)", "", &outcome_ids).await?;
    let mut alignments = Vec::with_capacity(tags.len());
    for mut tag in tags {
        let lo = tag
            .get("learning_outcome_id")
            .and_then(Value::as_i64)
            .and_then(|id| outcomes.iter().find(|o| o.get("id").and_then(Value::as_i64) == Some(id)))
            .cloned();
        let lo = match lo {
            Some(mut o) => {
                if let Some(d) = o.get_mut("data") {
                    // the serialized `data` column renders as its hash
                    let decoded = super::common::decode_yaml_json(d.as_str())?.unwrap_or(Value::Null);
                    *d = decoded;
                }
                o
            }
            None => Value::Null,
        };
        if let Value::Object(m) = &mut tag {
            m.insert("learning_outcome".into(), lo);
        }
        alignments.push(json!({ "content_tag": tag }));
    }
    if let Value::Object(m) = &mut bank {
        m.insert("learning_outcome_alignments".into(), Value::Array(alignments));
    }
    let mut out = json!({ "assessment_question_bank": bank });
    rails_json_times(&mut out);
    Ok(out)
}

async fn bank_destroy_action(
    call: Call,
    kind: BankCtxKind,
    raw_ctx_id: String,
    raw_bank_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_bank_ctx(&call, kind, &raw_ctx_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    let Some(bank_id) = parse_id(&raw_bank_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(bank) = qdb::find_assessment_question_bank(pool, bank_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if bank.context_type.as_deref() != Some(ctx.ctx_type) || bank.context_id != Some(ctx.ctx_id) {
        return Ok(call.error(ApiError::NotFound));
    }
    if !ctx.can_delete_bank() {
        return Ok(unauthorized(&call));
    }

    let now = call.ctx.clock.now_naive();
    let deleted = qdb::soft_delete_assessment_question_bank(pool, bank.id, now).await?;
    // `after_save :update_alignments` -> `LearningOutcome.update_alignments(self, context, [])`
    qdb::delete_bank_alignments_except(pool, bank.id, &[]).await?;
    let bank_mid = canvas_db::master_courses::content_migration_id(
        pool,
        "AssessmentQuestionBank",
        bank.id,
    )
    .await?;
    crate::master_courses::mark_downstream_if_child(
        pool,
        "AssessmentQuestionBank",
        bank.id,
        bank_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::AssessmentQuestionBank,
        &["workflow_state"],
        true,
        now,
    )
    .await?;
    Ok(add_web_no_store(call.json(serialize_bank_json(&deleted, None, None))))
}

// ============================================================================
// POST /{courses,accounts}/{id}/question_banks/{bank_id}/bookmark
// ============================================================================

pub async fn course_bank_bookmark(
    State(app): State<AppState>,
    Path((course_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bank_bookmark_action(call, BankCtxKind::Course, course_id, bank_id, lang)
    })
    .await
}

pub async fn account_bank_bookmark(
    State(app): State<AppState>,
    Path((account_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bank_bookmark_action(call, BankCtxKind::Account, account_id, bank_id, lang)
    })
    .await
}

async fn bank_bookmark_action(
    call: Call,
    _kind: BankCtxKind,
    _raw_ctx_id: String,
    raw_bank_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let Some(bank_id) = parse_id(&raw_bank_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(bank) = qdb::find_assessment_question_bank(pool, bank_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap_or(0);
    let now = call.ctx.clock.now_naive();

    if call.params.get("unbookmark") == Some("1") {
        let deleted = qdb::unbookmark_bank_for_user(pool, bank.id, me).await?;
        return Ok(add_web_no_store(call.json(Value::Number(deleted.into()))));
    }

    // Rails skips `require_context` for `bookmark` and checks `authorized_action(@bank, @current_user, :update)`
    // on `@bank.context`, NEVER on the URL context.
    let (bank_kind, bank_ctx_id) = match (bank.context_type.as_deref(), bank.context_id) {
        (Some("Course"), Some(cid)) => (BankCtxKind::Course, cid),
        (Some("Account"), Some(aid)) => (BankCtxKind::Account, aid),
        _ => return Err(Fallback::nil_method("grants_all_rights?")),
    };
    let bank_ctx = match resolve_bank_ctx(&call, bank_kind, &bank_ctx_id.to_string()).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    if !bank_ctx.can_update_bank() {
        return Ok(unauthorized(&call));
    }
    let row = qdb::bookmark_bank_for_user(pool, bank.id, me, now).await?;
    Ok(add_web_no_store(call.json(json!({
        "assessment_question_bank_user": {
            "id": row.id,
            "assessment_question_bank_id": row.assessment_question_bank_id,
            "user_id": row.user_id,
            "created_at": fmt_time(Some(row.created_at)),
            "updated_at": fmt_time(Some(row.updated_at)),
        }
    }))))
}

// ============================================================================
// POST /{courses,accounts}/{id}/question_banks/{bank_id}/move_questions
// ============================================================================

pub async fn course_bank_move_questions(
    State(app): State<AppState>,
    Path((course_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bank_move_questions_action(call, BankCtxKind::Course, course_id, bank_id, lang)
    })
    .await
}

pub async fn account_bank_move_questions(
    State(app): State<AppState>,
    Path((account_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bank_move_questions_action(call, BankCtxKind::Account, account_id, bank_id, lang)
    })
    .await
}

async fn bank_move_questions_action(
    call: Call,
    kind: BankCtxKind,
    raw_ctx_id: String,
    raw_bank_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_bank_ctx(&call, kind, &raw_ctx_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    let Some(bank_id) = parse_id(&raw_bank_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(new_bank_id) = call
        .params
        .get("assessment_question_bank_id")
        .and_then(|s| s.trim().parse::<i64>().ok())
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(bank) = qdb::find_assessment_question_bank(pool, bank_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if bank.context_type.as_deref() != Some(ctx.ctx_type) || bank.context_id != Some(ctx.ctx_id) {
        return Ok(call.error(ApiError::NotFound));
    }
    let Some(new_bank) = qdb::find_assessment_question_bank(pool, new_bank_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // Check authorization on both source and destination bank
    if !ctx.can_update_bank() {
        return Ok(unauthorized(&call));
    }
    let dest_same_ctx = new_bank.context_type.as_deref() == Some(ctx.ctx_type)
        && new_bank.context_id == Some(ctx.ctx_id);
    if !dest_same_ctx {
        let dest_can_manage = match (new_bank.context_type.as_deref(), new_bank.context_id) {
            (Some("Course"), Some(cid)) => {
                match resolve_bank_ctx(&call, BankCtxKind::Course, &cid.to_string()).await? {
                    Ok(dc) => dc.can_update_bank(),
                    Err(_) => false,
                }
            }
            (Some("Account"), Some(aid)) => {
                match resolve_bank_ctx(&call, BankCtxKind::Account, &aid.to_string()).await? {
                    Ok(dc) => dc.can_update_bank(),
                    Err(_) => false,
                }
            }
            _ => false,
        };
        if !dest_can_manage {
            return Ok(unauthorized(&call));
        }
    }

    let Some(Param::Hash(qmap)) = call.params.value("questions") else {
        return Ok(call.enc.render(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "error": "must specify questions to move" }),
        ));
    };
    if qmap.is_empty() {
        return Ok(call.enc.render(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "error": "must specify questions to move" }),
        ));
    }
    let mut ids = Vec::new();
    for (k, v) in qmap {
        let is_zero = matches!(v, Param::Str(s) | Param::Num(s) if s == "0")
            || matches!(v, Param::Bool(false) | Param::Null);
        if !is_zero {
            if let Ok(id) = k.trim().parse::<i64>() {
                if id != 0 {
                    ids.push(id);
                }
            }
        }
    }
    let now = call.ctx.clock.now_naive();
    if call.params.get("move") == Some("1") {
        qdb::move_assessment_questions_to_bank(pool, bank.id, &ids, new_bank.id).await?;
    } else {
        let dest_mid = canvas_db::master_courses::content_migration_id(
            pool,
            "AssessmentQuestionBank",
            new_bank.id,
        )
        .await?;
        if let Some(msg) = crate::master_courses::check_child_write_restrictions(
            pool,
            dest_mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::AssessmentQuestion,
            &["name", "question_data"],
        )
        .await?
        {
            return Ok(add_web_no_store(call.enc.render(
                StatusCode::BAD_REQUEST,
                crate::master_courses::locked_error_active_model_json(&msg),
            )));
        }
        qdb::copy_assessment_questions_to_bank(pool, bank.id, &ids, new_bank.id, now).await?;
        if !ids.is_empty() {
            crate::master_courses::mark_collection_downstream_if_child(
                pool,
                "AssessmentQuestionBank",
                new_bank.id,
                dest_mid.as_deref(),
                canvas_db::master_courses::RestrictedModel::AssessmentQuestion,
                &["name", "question_data"],
                true,
                now,
            )
            .await?;
        }
    }
    qdb::touch_assessment_question_banks(pool, &[bank.id, new_bank.id], now).await?;
    Ok(add_web_no_store(call.json(json!({}))))
}

// ============================================================================
// AssessmentQuestionsController (`create`, `update`, `destroy`)
// ============================================================================

pub async fn course_aq_create(
    State(app): State<AppState>,
    Path((course_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        aq_create_action(call, BankCtxKind::Course, course_id, bank_id, lang)
    })
    .await
}

pub async fn account_aq_create(
    State(app): State<AppState>,
    Path((account_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        aq_create_action(call, BankCtxKind::Account, account_id, bank_id, lang)
    })
    .await
}

pub async fn course_aq_put(
    State(app): State<AppState>,
    Path((course_id, bank_id, aq_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        aq_update_action(call, BankCtxKind::Course, course_id, bank_id, aq_id, lang)
    })
    .await
}

pub async fn account_aq_put(
    State(app): State<AppState>,
    Path((account_id, bank_id, aq_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        aq_update_action(call, BankCtxKind::Account, account_id, bank_id, aq_id, lang)
    })
    .await
}

pub async fn course_aq_delete(
    State(app): State<AppState>,
    Path((course_id, bank_id, aq_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        aq_destroy_action(call, BankCtxKind::Course, course_id, bank_id, aq_id, lang)
    })
    .await
}

pub async fn account_aq_delete(
    State(app): State<AppState>,
    Path((account_id, bank_id, aq_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        aq_destroy_action(call, BankCtxKind::Account, account_id, bank_id, aq_id, lang)
    })
    .await
}

pub async fn course_aq_post_item(
    State(app): State<AppState>,
    Path((course_id, bank_id, aq_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let form = is_form_content_type(&req);
    api::serve_json(app, req, move |call| async move {
        if !form {
            return Err(Fallback::NO_ROUTE);
        }
        match call.params.get("_method").unwrap_or("").to_ascii_lowercase().as_str() {
            "delete" => aq_destroy_action(call, BankCtxKind::Course, course_id, bank_id, aq_id, lang).await,
            "put" | "patch" => aq_update_action(call, BankCtxKind::Course, course_id, bank_id, aq_id, lang).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

pub async fn account_aq_post_item(
    State(app): State<AppState>,
    Path((account_id, bank_id, aq_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let form = is_form_content_type(&req);
    api::serve_json(app, req, move |call| async move {
        if !form {
            return Err(Fallback::NO_ROUTE);
        }
        match call.params.get("_method").unwrap_or("").to_ascii_lowercase().as_str() {
            "delete" => aq_destroy_action(call, BankCtxKind::Account, account_id, bank_id, aq_id, lang).await,
            "put" | "patch" => aq_update_action(call, BankCtxKind::Account, account_id, bank_id, aq_id, lang).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

fn extract_aq_form_data(call: &Call) -> Result<Map<String, Value>, Fallback> {
    if let Some(Param::Hash(aqh)) = call.params.value("assessment_question") {
        if let Some(Param::Hash(fd)) = aqh.get("form_question_data") {
            let mut m = Map::new();
            for (k, v) in fd {
                m.insert(k.clone(), param_to_json_pub(v));
            }
            return Ok(m);
        }
    }
    if let Some(Param::Hash(qh)) = call.params.value("question") {
        let mut m = Map::new();
        for (k, v) in qh {
            m.insert(k.clone(), param_to_json_pub(v));
        }
        return Ok(m);
    }
    Ok(Map::new())
}

async fn aq_create_action(
    call: Call,
    kind: BankCtxKind,
    raw_ctx_id: String,
    raw_bank_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_bank_ctx(&call, kind, &raw_ctx_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    let Some(bank_id) = parse_id(&raw_bank_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(bank) = qdb::find_assessment_question_bank(pool, bank_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if bank.workflow_state == "deleted"
        || bank.context_type.as_deref() != Some(ctx.ctx_type)
        || bank.context_id != Some(ctx.ctx_id)
    {
        return Ok(call.error(ApiError::NotFound));
    }
    if !ctx.manage_assignments_add && !ctx.manage_assignments_edit {
        return Ok(unauthorized(&call));
    }
    let bank_mid = canvas_db::master_courses::content_migration_id(
        pool,
        "AssessmentQuestionBank",
        bank.id,
    )
    .await?;
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        bank_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::AssessmentQuestion,
        &["name", "question_data"],
    )
    .await?
    {
        return Ok(add_web_no_store(call.enc.render(
            StatusCode::BAD_REQUEST,
            crate::master_courses::locked_error_active_model_json(&msg),
        )));
    }

    let incoming = extract_aq_form_data(&call)?;
    let mut qdata = build_question_data_pub(&incoming, None, None)?;
    let aq_name = qdata
        .get("question_name")
        .and_then(Value::as_str)
        .unwrap_or("Question")
        .to_string();
    let files = super::questions_crud::QuestionFiles::plan(
        &call, ctx.ctx_type, ctx.ctx_id, ctx.root_account_id, &qdata,
    ).await?;
    let aq_yaml = yaml::encode(&json_to_yaml(&Value::Object(qdata.clone())));
    let now = call.ctx.clock.now_naive();
    let aq = qdb::insert_assessment_question(
        pool,
        bank.id,
        ctx.ctx_type,
        ctx.ctx_id,
        &aq_name,
        &aq_yaml,
        ctx.root_account_id,
        now,
    )
    .await?;
    version_assessment_question(pool, &aq, true, &[], now).await?;
    qdb::touch_assessment_question_banks(pool, &[bank.id], now).await?;
    crate::master_courses::mark_collection_downstream_if_child(
        pool,
        "AssessmentQuestionBank",
        bank.id,
        bank_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::AssessmentQuestion,
        &["name", "question_data"],
        true,
        now,
    )
    .await?;
    let mut aq = aq;
    if let Some(files) = files {
        files.apply(pool, &mut aq, ctx.root_account_id, &mut qdata, now).await.map_err(Fallback::after_write)?;
        version_assessment_question(pool, &aq, false, &[], now).await?;
    }
    let mut response = serialize_aq_as_question_json(&aq).map_err(Fallback::after_write)?;
    super::common::rewrite_question_html_in(
        &call, &mut response, ctx.ctx_type, ctx.ctx_id, &format!("assessment_question_{}", aq.id),
    ).await.map_err(Fallback::after_write)?;
    Ok(add_web_no_store(call.json(response)))
}

async fn aq_update_action(
    call: Call,
    kind: BankCtxKind,
    raw_ctx_id: String,
    raw_bank_id: String,
    raw_aq_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_bank_ctx(&call, kind, &raw_ctx_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    let Some(bank_id) = parse_id(&raw_bank_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(aq_id) = parse_id(&raw_aq_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(bank) = qdb::find_assessment_question_bank(pool, bank_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if bank.workflow_state == "deleted"
        || bank.context_type.as_deref() != Some(ctx.ctx_type)
        || bank.context_id != Some(ctx.ctx_id)
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let Some(existing) = qdb::find_assessment_question(pool, aq_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if existing.assessment_question_bank_id != Some(bank.id) {
        return Ok(call.error(ApiError::NotFound));
    }
    if !ctx.manage_assignments_edit {
        return Ok(unauthorized(&call));
    }

    let incoming = extract_aq_form_data(&call)?;
    let prev_val = decode_yaml_json(existing.question_data.as_deref())?;
    let prev_map = prev_val.as_ref().and_then(Value::as_object);
    let mut qdata = build_question_data_pub(&incoming, prev_map, Some(existing.id))?;
    let aq_name = qdata
        .get("question_name")
        .and_then(Value::as_str)
        .unwrap_or("Question")
        .to_string();
    let files = super::questions_crud::QuestionFiles::plan(
        &call, ctx.ctx_type, ctx.ctx_id, ctx.root_account_id, &qdata,
    ).await?;
    let aq_yaml = yaml::encode(&json_to_yaml(&Value::Object(qdata.clone())));
    let bank_mid = canvas_db::master_courses::content_migration_id(
        pool,
        "AssessmentQuestionBank",
        bank.id,
    )
    .await?;
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if existing.name.as_deref() != Some(aq_name.as_str()) { mc_changed.push("name"); }
    if existing.question_data.as_deref() != Some(aq_yaml.as_str()) { mc_changed.push("question_data"); }
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        bank_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::AssessmentQuestion,
        &mc_changed,
    )
    .await?
    {
        return Ok(add_web_no_store(call.enc.render(
            StatusCode::BAD_REQUEST,
            crate::master_courses::locked_error_active_model_json(&msg),
        )));
    }
    let now = call.ctx.clock.now_naive();
    let updated = qdb::update_assessment_question_independent(
        pool,
        existing.id,
        &aq_name,
        &aq_yaml,
        now,
    )
    .await?;
    version_assessment_question(pool, &updated, false, &["assessment_question_bank_id", "workflow_state", "question_data", "name"], now).await?;
    qdb::touch_assessment_question_banks(pool, &[bank.id], now).await?;
    crate::master_courses::mark_collection_downstream_if_child(
        pool,
        "AssessmentQuestionBank",
        bank.id,
        bank_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::AssessmentQuestion,
        &mc_changed,
        false,
        now,
    )
    .await?;
    let mut updated = updated;
    if let Some(files) = files {
        files.apply(pool, &mut updated, ctx.root_account_id, &mut qdata, now).await.map_err(Fallback::after_write)?;
        version_assessment_question(pool, &updated, false, &["assessment_question_bank_id", "workflow_state", "question_data", "name"], now).await?;
    }
    let mut response = serialize_aq_as_question_json(&updated).map_err(Fallback::after_write)?;
    super::common::rewrite_question_html_in(
        &call, &mut response, ctx.ctx_type, ctx.ctx_id, &format!("assessment_question_{}", updated.id),
    ).await.map_err(Fallback::after_write)?;
    Ok(add_web_no_store(call.json(response)))
}

async fn aq_destroy_action(
    call: Call,
    kind: BankCtxKind,
    raw_ctx_id: String,
    raw_bank_id: String,
    raw_aq_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_bank_ctx(&call, kind, &raw_ctx_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    let Some(bank_id) = parse_id(&raw_bank_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(aq_id) = parse_id(&raw_aq_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(bank) = qdb::find_assessment_question_bank(pool, bank_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if bank.workflow_state == "deleted"
        || bank.context_type.as_deref() != Some(ctx.ctx_type)
        || bank.context_id != Some(ctx.ctx_id)
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let Some(existing) = qdb::find_assessment_question(pool, aq_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if existing.assessment_question_bank_id != Some(bank.id) {
        return Ok(call.error(ApiError::NotFound));
    }
    if !ctx.manage_assignments_delete && !ctx.manage_assignments_edit {
        return Ok(unauthorized(&call));
    }

    let now = call.ctx.clock.now_naive();
    let deleted = qdb::soft_delete_assessment_question(pool, existing.id, now).await?;
    qdb::touch_assessment_question_banks(pool, &[bank.id], now).await?;
    let bank_mid = canvas_db::master_courses::content_migration_id(
        pool,
        "AssessmentQuestionBank",
        bank.id,
    )
    .await?;
    crate::master_courses::mark_collection_downstream_if_child(
        pool,
        "AssessmentQuestionBank",
        bank.id,
        bank_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::AssessmentQuestion,
        &["workflow_state"],
        true,
        now,
    )
    .await?;
    Ok(add_web_no_store(call.json(serialize_aq_json(
        &deleted,
        bank.context_type.as_deref(),
        bank.context_id,
    ).map_err(Fallback::after_write)?)))
}
