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
use axum::response::Response;
use canvas_core::yaml;
use canvas_db::quizzes_store::{self as qdb, AssessmentQuestionBankRow, AssessmentQuestionRow};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::super::accounts::{self, Perm as AccountPerm};
use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized,
};
use super::common::{
    decode_yaml_json, eval_course_perms, fmt_time, json_to_yaml, load_course_perm, parse_id,
};
use super::questions_crud::{build_question_data_pub, param_to_json_pub};
use super::show_page::{datetime_string_utc, html_escape, is_utc_tz, masked_csrf_token};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page as ApiPage, Param};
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
    let accept = req
        .headers()
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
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
    if let Some(a) = accept {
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
            let scope = canvas_policy::enrollment_facts::GroupScope {
                users: me.into_iter().map(UserId).collect(),
                accounts: vec![AccountId(account.id), AccountId(root_id)],
                ..Default::default()
            };
            let mut perm = AccountPerm::load(call, &scope).await?;
            let (read_qb, add, edit, del) = perm
                .ask(|p| {
                    let a = &p.facts.accounts[&AccountId(account.id)];
                    let u = me.map(UserId);
                    (
                        p.grants(a, u, "read_question_banks"),
                        p.grants(a, u, "manage_assignments_add"),
                        p.grants(a, u, "manage_assignments_edit"),
                        p.grants(a, u, "manage_assignments_delete"),
                    )
                })
                .await?;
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

fn add_web_no_store(mut resp: Response) -> Response {
    if resp.status().is_success() {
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

fn build_aq_version_yaml(aq: &AssessmentQuestionRow) -> String {
    use canvas_core::yaml::Value as Y;
    let opt_str = |s: &Option<String>| match s {
        Some(v) => Y::Str(v.clone()),
        None => Y::Nil,
    };
    let opt_i64 = |n: Option<i64>| match n {
        Some(v) => Y::Int(v),
        None => Y::Nil,
    };
    let opt_i32 = |n: Option<i32>| match n {
        Some(v) => Y::Int(v as i64),
        None => Y::Nil,
    };
    let opt_dt = |d: Option<chrono::NaiveDateTime>| match d {
        Some(dt) => Y::Str(dt.format("%Y-%m-%d %H:%M:%S%.6f Z").to_string()),
        None => Y::Nil,
    };
    let qdata_yaml = aq
        .question_data
        .as_deref()
        .and_then(|s| decode_yaml_json(Some(s)).ok().flatten())
        .map(|v| json_to_yaml(&v))
        .unwrap_or(Y::Nil);
    let entries = vec![
        (Y::Str("id".into()), Y::Int(aq.id)),
        (Y::Str("name".into()), opt_str(&aq.name)),
        (Y::Str("question_data".into()), qdata_yaml),
        (Y::Str("context_id".into()), opt_i64(aq.context_id)),
        (Y::Str("context_type".into()), opt_str(&aq.context_type)),
        (Y::Str("workflow_state".into()), opt_str(&aq.workflow_state)),
        (Y::Str("created_at".into()), opt_dt(aq.created_at)),
        (Y::Str("updated_at".into()), opt_dt(aq.updated_at)),
        (
            Y::Str("assessment_question_bank_id".into()),
            opt_i64(aq.assessment_question_bank_id),
        ),
        (Y::Str("deleted_at".into()), opt_dt(aq.deleted_at)),
        (Y::Str("migration_id".into()), opt_str(&aq.migration_id)),
        (Y::Str("position".into()), opt_i32(aq.position)),
        (Y::Str("root_account_id".into()), opt_i64(aq.root_account_id)),
    ];
    yaml::encode(&Y::Hash(entries))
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
        page::serve(app, req, move |req| {
            banks_index_html_inner(req, BankCtxKind::Course, course_id)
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
        page::serve(app, req, move |req| {
            banks_index_html_inner(req, BankCtxKind::Account, account_id)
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
        page::serve(app, req, move |req| {
            banks_index_html_inner(req, BankCtxKind::User, user_id)
        })
        .await
    }
}

async fn banks_index_json_action(
    call: Call,
    kind: BankCtxKind,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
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
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap_or(0);

    let mut banks = if kind == BankCtxKind::User {
        qdb::list_bookmarked_banks_for_user(pool, me).await?
    } else {
        qdb::list_active_banks_for_context(pool, ctx.ctx_type, ctx.ctx_id).await?
    };

    if call.params.get("include_bookmarked") == Some("1") && kind != BankCtxKind::User {
        let bm = qdb::list_bookmarked_banks_for_user(pool, me).await?;
        banks.extend(bm);
    }
    if call.params.get("inherited") == Some("1") && kind != BankCtxKind::User {
        let acct_id = if kind == BankCtxKind::Account {
            ctx.ctx_id
        } else {
            // Course's direct account id
            let crows = canvas_db::serializer_rows::courses(pool, &[ctx.ctx_id]).await?;
            crows.first().map(|c| c.account_id).unwrap_or(ctx.root_account_id)
        };
        let chain = qdb::account_chain_for_ip_filters(pool, acct_id).await?;
        let acct_ids: Vec<i64> = chain
            .into_iter()
            .map(|a| a.id)
            .filter(|&id| !(kind == BankCtxKind::Account && id == ctx.ctx_id))
            .collect();
        if !acct_ids.is_empty() {
            let inh = qdb::list_active_banks_for_accounts(pool, &acct_ids).await?;
            banks.extend(inh);
        }
    }

    // Deduplicate by id
    let mut seen = HashSet::new();
    banks.retain(|b| seen.insert(b.id));

    if call.params.get("managed") == Some("1") {
        // Filter to banks the user can manage (`read_question_banks && manage_assignments_edit`)
        if banks.iter().any(|b| {
            b.context_type.as_deref() != Some(ctx.ctx_type) || b.context_id != Some(ctx.ctx_id)
        }) {
            return Err(Fallback("question_banks index managed cross-context"));
        }
        if !ctx.can_update_bank() {
            banks.clear();
        }
    }

    banks.sort_by(|a, b| {
        let ta = a.title.as_deref().unwrap_or("\u{ffff}").to_lowercase();
        let tb = b.title.as_deref().unwrap_or("\u{ffff}").to_lowercase();
        ta.cmp(&tb).then_with(|| a.id.cmp(&b.id))
    });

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
        .map(|x| datetime_string_utc(x.updated_at, now))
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

async fn banks_index_html_inner(
    req: Req,
    kind: BankCtxKind,
    raw_id: String,
) -> Result<Response, Fallback> {
    if raw_id.contains('.') {
        return Err(Fallback("question_banks#index format suffix"));
    }
    if kind == BankCtxKind::User {
        return Err(Fallback("question_banks#index user html shell"));
    }
    let Some(ctx_id) = parse_id(&raw_id)? else {
        return Err(Fallback("question_banks#index non-numeric id"));
    };
    if req.params.get("include_bookmarked").is_some()
        || req.params.get("inherited").is_some()
        || req.params.get("managed").is_some()
    {
        return Err(Fallback("question_banks#index filtered html"));
    }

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
        return Err(Fallback("question_banks#index unauthorized html"));
    }
    let ctx_tz = if kind == BankCtxKind::Course {
        qdb::course_time_zone(pool, ctx_id).await?
    } else {
        None
    };
    let eff_tz = shell.user.time_zone.as_deref().or(ctx_tz.as_deref());
    if !is_utc_tz(eff_tz) {
        return Err(Fallback("question_banks#index non-utc timezone"));
    }

    let mut banks = qdb::list_active_banks_for_context(pool, kind.db_type(), ctx_id).await?;
    banks.sort_by(|a, b| {
        let ta = a.title.as_deref().unwrap_or("\u{ffff}").to_lowercase();
        let tb = b.title.as_deref().unwrap_or("\u{ffff}").to_lowercase();
        ta.cmp(&tb).then_with(|| a.id.cmp(&b.id))
    });
    let bank_ids: Vec<i64> = banks.iter().map(|b| b.id).collect();
    let counts = qdb::count_active_questions_by_bank_ids(pool, &bank_ids).await?;
    let bookmarked_ids = qdb::user_bookmarked_bank_ids(pool, me, &bank_ids).await?;

    let prefix = kind.url_prefix(ctx_id);
    let origin = &shell.base_url;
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
    let csrf = html_escape(&masked_csrf_token(&req));
    let _ = write!(
        body,
        r#"<form id="edit_bank_form" style="display: none;" action="" accept-charset="UTF-8" method="post">
  <input type="hidden" name="authenticity_token" value="{csrf}" autocomplete="off" />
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
        body.push_str(&render_bank_item_html(
            Some(b),
            &prefix,
            true,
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
        title: Some("Question Banks".into()),
        js_bundles: vec!["question_banks"],
        css_bundles: vec!["quizzes"],
        crumbs: vec![Crumb::link(
            "Question Banks",
            format!("{prefix}/question_banks"),
        )],
        active_tab: Some("question_banks"),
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
        return Err(Fallback("question_banks#index missing shell"));
    };
    page::render(&req, &shell, page).await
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
    api::serve(app, req, move |call| {
        bank_questions_action(call, BankCtxKind::Course, course_id, bank_id, lang)
    })
    .await
}

pub async fn account_bank_questions(
    State(app): State<AppState>,
    Path((account_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        bank_questions_action(call, BankCtxKind::Account, account_id, bank_id, lang)
    })
    .await
}

async fn bank_questions_action(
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
        return Err(Fallback("question_banks#questions bank not found"));
    };
    if bank.workflow_state == "deleted" {
        return Err(Fallback("question_banks#questions deleted bank"));
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap_or(0);
    let bookmarked = qdb::user_has_bookmarked_bank(pool, bank.id, me).await?;

    let same_ctx = bank.context_type.as_deref() == Some(ctx.ctx_type)
        && bank.context_id == Some(ctx.ctx_id);
    if same_ctx || bookmarked {
        if !ctx.can_read_bank(bookmarked) {
            return Ok(unauthorized(&call));
        }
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
        let chain = qdb::account_chain_for_ip_filters(pool, acct_id).await?;
        let inherited = bank.context_type.as_deref() == Some("Account")
            && bank.context_id.is_some_and(|cid| chain.iter().any(|a| a.id == cid));
        if !inherited {
            return Err(Fallback("question_banks#questions not inherited"));
        }
    } else {
        return Err(Fallback("question_banks#questions bank not in context"));
    }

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
    Ok(add_web_no_store(api::with_link(res, &link)))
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
    api::serve_json(app, req, move |call| {
        banks_create_action(call, BankCtxKind::Course, course_id, lang, accept, is_xhr)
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
    api::serve_json(app, req, move |call| {
        banks_create_action(call, BankCtxKind::Account, account_id, lang, accept, is_xhr)
    })
    .await
}

async fn banks_create_action(
    call: Call,
    kind: BankCtxKind,
    raw_ctx_id: String,
    lang: Option<String>,
    accept: Option<String>,
    is_xhr: bool,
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

    let Some(Param::Hash(h)) = call.params.value("assessment_question_bank") else {
        return Err(Fallback("question_banks#create missing bank hash"));
    };
    if h.contains_key("alignments") {
        return Err(Fallback("question_banks#create with alignments"));
    }
    let raw_title = h.get("title").and_then(|p| match p {
        Param::Str(s) | Param::Num(s) => Some(s.clone()),
        _ => None,
    });
    let title = match raw_title.as_deref().map(str::trim) {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => format!("No Name - {}", ctx.ctx_name),
    };
    if title.chars().count() > 255 {
        return Err(Fallback("question_banks#create title too long"));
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
            return Err(Fallback("question_banks POST item without form body"));
        }
        match call.params.get("_method").unwrap_or("").to_ascii_lowercase().as_str() {
            "delete" => bank_destroy_action(call, BankCtxKind::Course, course_id, bank_id, lang).await,
            "put" | "patch" => bank_update_action(call, BankCtxKind::Course, course_id, bank_id, lang).await,
            _ => Err(Fallback("question_banks POST item unknown _method")),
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
            return Err(Fallback("question_banks POST item without form body"));
        }
        match call.params.get("_method").unwrap_or("").to_ascii_lowercase().as_str() {
            "delete" => bank_destroy_action(call, BankCtxKind::Account, account_id, bank_id, lang).await,
            "put" | "patch" => bank_update_action(call, BankCtxKind::Account, account_id, bank_id, lang).await,
            _ => Err(Fallback("question_banks POST item unknown _method")),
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
    if ctx.ctx_type == "Course" && qdb::course_has_master_course(pool, ctx.ctx_id).await? {
        return Err(Fallback("question_banks#update master course"));
    }

    let Some(Param::Hash(h)) = call.params.value("assessment_question_bank") else {
        return Err(Fallback("question_banks#update missing bank hash"));
    };
    if h.contains_key("alignments") {
        return Err(Fallback("question_banks#update with alignments"));
    }
    if qdb::bank_has_learning_outcome_alignments(pool, bank.id).await? {
        return Err(Fallback("question_banks#update existing alignments json"));
    }
    let raw_title = h.get("title").and_then(|p| match p {
        Param::Str(s) | Param::Num(s) => Some(s.clone()),
        _ => None,
    });
    let new_title = match raw_title.as_deref().map(str::trim) {
        Some(t) if !t.is_empty() => t.to_string(),
        Some(_) => format!("No Name - {}", ctx.ctx_name),
        None => bank.title.clone().unwrap_or_else(|| format!("No Name - {}", ctx.ctx_name)),
    };
    if new_title.chars().count() > 255 {
        return Err(Fallback("question_banks#update title too long"));
    }

    let now = call.ctx.clock.now_naive();
    let updated = qdb::update_assessment_question_bank_title(pool, bank.id, &new_title, now).await?;
    let mut inner = serialize_bank_inner(&updated, None, None);
    inner.insert("learning_outcome_alignments".into(), Value::Array(Vec::new()));
    Ok(add_web_no_store(
        call.json(json!({ "assessment_question_bank": Value::Object(inner) })),
    ))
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
    if ctx.ctx_type == "Course" && qdb::course_has_master_course(pool, ctx.ctx_id).await? {
        return Err(Fallback("question_banks#destroy master course"));
    }
    if qdb::bank_has_learning_outcome_alignments(pool, bank.id).await? {
        return Err(Fallback("question_banks#destroy with alignments"));
    }

    let now = call.ctx.clock.now_naive();
    let deleted = qdb::soft_delete_assessment_question_bank(pool, bank.id, now).await?;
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
        _ => return Err(Fallback("question_banks#bookmark unknown bank context")),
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
    if ctx.ctx_type == "Course" && qdb::course_has_master_course(pool, ctx.ctx_id).await? {
        return Err(Fallback("question_banks#update master course"));
    }
    let dest_same_ctx = new_bank.context_type.as_deref() == Some(ctx.ctx_type)
        && new_bank.context_id == Some(ctx.ctx_id);
    if !dest_same_ctx {
        return Err(Fallback("question_banks#move_questions cross-context destination"));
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
        qdb::copy_assessment_questions_to_bank(pool, bank.id, &ids, new_bank.id, now).await?;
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
            return Err(Fallback("assessment_questions POST item without form body"));
        }
        match call.params.get("_method").unwrap_or("").to_ascii_lowercase().as_str() {
            "delete" => aq_destroy_action(call, BankCtxKind::Course, course_id, bank_id, aq_id, lang).await,
            "put" | "patch" => aq_update_action(call, BankCtxKind::Course, course_id, bank_id, aq_id, lang).await,
            _ => Err(Fallback("assessment_questions POST item unknown _method")),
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
            return Err(Fallback("assessment_questions POST item without form body"));
        }
        match call.params.get("_method").unwrap_or("").to_ascii_lowercase().as_str() {
            "delete" => aq_destroy_action(call, BankCtxKind::Account, account_id, bank_id, aq_id, lang).await,
            "put" | "patch" => aq_update_action(call, BankCtxKind::Account, account_id, bank_id, aq_id, lang).await,
            _ => Err(Fallback("assessment_questions POST item unknown _method")),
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
    if ctx.ctx_type == "Course" && qdb::course_has_master_course(pool, ctx.ctx_id).await? {
        return Err(Fallback("assessment_questions#create master course"));
    }

    let incoming = extract_aq_form_data(&call)?;
    let qdata = build_question_data_pub(&incoming, None, None)?;
    let aq_name = qdata
        .get("question_name")
        .and_then(Value::as_str)
        .unwrap_or("Question")
        .to_string();
    let aq_yaml = yaml::encode(&json_to_yaml(&Value::Object(qdata)));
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
    let ver_yaml = build_aq_version_yaml(&aq);
    qdb::insert_assessment_question_version(pool, aq.id, &ver_yaml, now).await?;
    qdb::touch_assessment_question_banks(pool, &[bank.id], now).await?;
    Ok(add_web_no_store(call.json(serialize_aq_as_question_json(&aq)?)))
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
    if ctx.ctx_type == "Course" && qdb::course_has_master_course(pool, ctx.ctx_id).await? {
        return Err(Fallback("assessment_questions#update master course"));
    }

    let incoming = extract_aq_form_data(&call)?;
    let prev_val = decode_yaml_json(existing.question_data.as_deref())?;
    let prev_map = prev_val.as_ref().and_then(Value::as_object);
    let qdata = build_question_data_pub(&incoming, prev_map, Some(existing.id))?;
    let aq_name = qdata
        .get("question_name")
        .and_then(Value::as_str)
        .unwrap_or("Question")
        .to_string();
    let aq_yaml = yaml::encode(&json_to_yaml(&Value::Object(qdata)));
    let now = call.ctx.clock.now_naive();
    let updated = qdb::update_assessment_question_independent(
        pool,
        existing.id,
        &aq_name,
        &aq_yaml,
        now,
    )
    .await?;
    let ver_yaml = build_aq_version_yaml(&updated);
    qdb::insert_assessment_question_version(pool, updated.id, &ver_yaml, now).await?;
    qdb::touch_assessment_question_banks(pool, &[bank.id], now).await?;
    Ok(add_web_no_store(call.json(serialize_aq_as_question_json(&updated)?)))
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
    if ctx.ctx_type == "Course" && qdb::course_has_master_course(pool, ctx.ctx_id).await? {
        return Err(Fallback("assessment_questions#destroy master course"));
    }

    let now = call.ctx.clock.now_naive();
    let deleted = qdb::soft_delete_assessment_question(pool, existing.id, now).await?;
    qdb::touch_assessment_question_banks(pool, &[bank.id], now).await?;
    Ok(add_web_no_store(call.json(serialize_aq_json(
        &deleted,
        bank.context_type.as_deref(),
        bank.context_id,
    )?)))
}
