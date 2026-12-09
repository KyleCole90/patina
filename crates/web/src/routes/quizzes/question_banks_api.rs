//! `AssessmentQuestionBanksController` (the question banks API):
//! - `GET /api/v1/question_banks` (`index`)
//! - `GET /api/v1/question_banks/{id}` (`show`)
//! - `GET /api/v1/question_banks/{id}/questions` (`questions`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::quizzes_store::{self as qdb, AssessmentQuestionBankRow, AssessmentQuestionRow};
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Map, Value, json};

use super::super::courses::{Outcome, accept_language, english, ruby_array, unauthorized};
use super::common::{QUESTION_DATA_OUTPUT_FIELDS, decode_yaml_json, fmt_time, load_course_perm, site_admin_feature_enabled};
use crate::AppState;
use crate::api::{self, Call, Fallback, Page};

pub async fn index(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, lang)).await
}

pub async fn show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, id, lang)).await
}

pub async fn questions(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| questions_action(call, id, lang)).await
}

/// A bank's context, as `Course.find` / `Account.find` load it.
enum BankContext {
    Course(i64),
    Account { id: i64, root_id: i64 },
}

impl BankContext {
    /// `Course.find(id)` or `Account.find(id)`; `None` is `RecordNotFound`.
    async fn find(call: &Call, ctx_type: &str, raw_id: &str) -> Result<Option<BankContext>, Fallback> {
        let Some(id) = crate::api::find::find_id(raw_id)? else {
            return Ok(None);
        };
        let pool = call.ctx.app.db.default_pool();
        match ctx_type {
            "Course" => {
                let Some(course) = canvas_db::serializer_rows::courses(pool, &[id]).await?.pop() else {
                    return Ok(None);
                };
                if course.workflow_state == "deleted" {
                    return Err(Fallback("question_banks api deleted course"));
                }
                Ok(Some(BankContext::Course(course.id)))
            }
            "Account" => {
                let Some(account) = canvas_db::accounts_rows::find_account(pool, id).await? else {
                    return Ok(None);
                };
                let root_id = if account.root_account_id != 0 { account.root_account_id } else { account.id };
                Ok(Some(BankContext::Account { id: account.id, root_id }))
            }
            _ => Err(Fallback("question_banks api context type")),
        }
    }

    /// `context.grants_right?(user, :read_question_banks)`
    async fn read_question_banks(&self, call: &Call) -> Result<bool, Fallback> {
        match *self {
            BankContext::Course(id) => {
                let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
                let mut perm = load_course_perm(call, id, &[]).await?;
                perm.ask(|p| p.grants(&p.facts.courses[&CourseId(id)], me, "read_question_banks")).await
            }
            BankContext::Account { id, root_id } => {
                Ok(super::question_banks::account_bank_rights(call, id, root_id).await?.0)
            }
        }
    }

    fn type_and_id(&self) -> (&'static str, i64) {
        match *self {
            BankContext::Course(id) => ("Course", id),
            BankContext::Account { id, .. } => ("Account", id),
        }
    }
}

/// `question_bank_json`: `api_json(bank, only: [...])` in column order, then
/// the question count and `context_code`.
fn bank_json(b: &AssessmentQuestionBankRow, count: Option<i64>) -> Result<Value, Fallback> {
    let (Some(ctx_type), Some(ctx_id)) = (b.context_type.as_deref(), b.context_id) else {
        return Err(Fallback("question_banks api bank without a context"));
    };
    let code = match ctx_type {
        "Course" => "course",
        "Account" => "account",
        _ => return Err(Fallback("question_banks api context type")),
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(b.id));
    m.insert("context_id".into(), json!(ctx_id));
    m.insert("context_type".into(), json!(ctx_type));
    m.insert("title".into(), json!(b.title));
    m.insert("workflow_state".into(), json!(b.workflow_state));
    m.insert("created_at".into(), fmt_time(Some(b.created_at)));
    m.insert("updated_at".into(), fmt_time(Some(b.updated_at)));
    if let Some(n) = count {
        m.insert("assessment_question_count".into(), json!(n));
    }
    m.insert("context_code".into(), json!(format!("{code}_{ctx_id}")));
    Ok(Value::Object(m))
}

/// `include_question_count: params[:include_question_count]`: any value is truthy.
fn include_count(call: &Call) -> bool {
    call.params.get("include_question_count").is_some()
}

async fn index_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    // `require_context`
    let present = |k: &str| call.params.get(k).filter(|v| !v.trim().is_empty()).map(str::to_string);
    let (Some(ctx_type), Some(ctx_id)) = (present("context_type"), present("context_id")) else {
        return Ok(bad_request(&call, "context_type and context_id are required"));
    };
    if ctx_type != "Course" && ctx_type != "Account" {
        return Ok(bad_request(&call, "context_type must be 'Course' or 'Account'"));
    }
    let Some(ctx) = BankContext::find(&call, &ctx_type, &ctx_id).await? else {
        return Ok(refuse(&call));
    };
    if !ctx.read_question_banks(&call).await? {
        return Ok(refuse(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let (t, id) = ctx.type_and_id();
    let banks = qdb::list_active_banks_for_context(pool, t, id).await?;
    let mut out = Vec::with_capacity(banks.len());
    for b in &banks {
        let count = match include_count(&call) {
            true => Some(qdb::count_active_assessment_questions(pool, b.id).await?),
            false => None,
        };
        out.push(bank_json(b, count)?);
    }
    Ok(call.json(Value::Array(out)))
}

fn bad_request(call: &Call, msg: &str) -> Response {
    call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": msg }))
}

/// `render_unauthorized_action`; logged out, Rails' 401 here carries no
/// `no-store`.
fn refuse(call: &Call) -> Response {
    match call.ctx.login {
        Some(_) => unauthorized(call),
        None => call.error(crate::api::ApiError::Unauthenticated),
    }
}

/// `require_bank`, then `authorized_action(@bank, @current_user, :read)`.
async fn readable_bank(call: &Call, raw_id: &str) -> Result<Result<AssessmentQuestionBankRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let bank = match crate::api::find::find_id(raw_id)? {
        Some(id) => qdb::find_assessment_question_bank(pool, id).await?,
        None => None,
    };
    let Some(bank) = bank else {
        return Ok(Err(refuse(call)));
    };
    let (Some(ctx_type), Some(ctx_id)) = (bank.context_type.as_deref(), bank.context_id) else {
        return Err(Fallback("question_banks api bank without a context"));
    };
    let Some(ctx) = BankContext::find(call, ctx_type, &ctx_id.to_string()).await? else {
        return Err(Fallback("question_banks api bank context not found"));
    };
    if ctx.read_question_banks(call).await? {
        return Ok(Ok(bank));
    }
    // `assessment_question_bank_users.where(user_id: user).exists?`
    if let Some(l) = &call.ctx.login {
        if qdb::user_has_bookmarked_bank(pool, bank.id, l.user.id).await? {
            return Ok(Ok(bank));
        }
    }
    Ok(Err(refuse(call)))
}

async fn show_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    let raw_id = crate::api::format::api_id(&raw_id)?.to_string();
    english(&call, lang.as_deref()).await?;
    let bank = match readable_bank(&call, &raw_id).await? {
        Ok(b) => b,
        Err(resp) => return Ok(resp),
    };
    let pool = call.ctx.app.db.default_pool();
    let count = match include_count(&call) {
        true => Some(qdb::count_active_assessment_questions(pool, bank.id).await?),
        false => None,
    };
    Ok(call.json(bank_json(&bank, count)?))
}

async fn questions_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    crate::api::format::api_segment(&raw_id)?;
    english(&call, lang.as_deref()).await?;
    let bank = match readable_bank(&call, &raw_id).await? {
        Ok(b) => b,
        Err(resp) => return Ok(resp),
    };
    if ruby_array(&call.params, "include").unwrap_or_default().iter().any(|i| i == "assessment_question") {
        // `question.assessment_question` on an AssessmentQuestion: NoMethodError
        return Err(Fallback("question_banks api include assessment_question"));
    }
    if site_admin_feature_enabled(&call, "ams_add_question_bank_to_quiz_question").await? {
        return Err(Fallback("question_banks api ams_add_question_bank_to_quiz_question"));
    }
    let plain_html = ruby_array(&call.params, "include").unwrap_or_default().iter().any(|i| i == "plain_html");
    let pool = call.ctx.app.db.default_pool();
    let total = qdb::count_active_assessment_questions(pool, bank.id).await?;
    let page = Page::from_params(&call.params, total as usize).ok_or(Fallback::INVALID_PAGE)?;
    let offset = (page.current - 1).saturating_mul(i128::from(page.per_page));
    let offset = i64::try_from(offset).map_err(|_| Fallback("question_banks api page past i64"))?;
    let rows = qdb::page_active_assessment_questions(pool, bank.id, page.per_page, offset).await?;
    let (ctx_type, ctx_id) = match (bank.context_type.as_deref(), bank.context_id) {
        (Some(t @ ("Course" | "Account")), Some(id)) => (t, id),
        _ => return Err(Fallback("question_banks api context type")),
    };
    let mut out = Vec::with_capacity(rows.len());
    for aq in &rows {
        let mut v = aq_question_json(aq)?;
        if !plain_html {
            super::common::rewrite_question_html_in(&call, &mut v, ctx_type, ctx_id, &format!("quiz_question_{}", aq.id)).await?;
        }
        out.push(v);
    }
    let path = format!("/api/v1/question_banks/{}/questions", bank.id);
    let link = page.link_header(&path, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `question_json(assessment_question)`: `api_json(only:
/// API_ALLOWED_QUESTION_OUTPUT_FIELDS)` keeps the columns an
/// AssessmentQuestion has (id, created_at, assessment_question_bank_id,
/// position, in column order), then each question data field is set; an
/// existing key (`position`) keeps its place.
fn aq_question_json(aq: &AssessmentQuestionRow) -> Result<Value, Fallback> {
    let qdata = decode_yaml_json(aq.question_data.as_deref())?.unwrap_or_else(|| json!({}));
    let qobj = qdata.as_object();
    let mut m = Map::new();
    m.insert("id".into(), json!(aq.id));
    m.insert("created_at".into(), fmt_time(aq.created_at));
    m.insert("assessment_question_bank_id".into(), json!(aq.assessment_question_bank_id));
    m.insert("position".into(), json!(aq.position));
    for &field in QUESTION_DATA_OUTPUT_FIELDS {
        m.insert(field.into(), qobj.and_then(|o| o.get(field)).cloned().unwrap_or(Value::Null));
    }
    Ok(Value::Object(m))
}
