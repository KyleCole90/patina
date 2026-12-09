//! `BlackoutDatesController` index, show, new, create, update and destroy, in
//! a Course (`/api/v1/courses/:course_id/blackout_dates`) or Account
//! (`/api/v1/accounts/:account_id/blackout_dates`) context.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::blackout_dates_rows::{self as db, BlackoutDateRow};
use canvas_flags::Env as FlagEnv;
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::load::{Scope, load};
use chrono::NaiveDate;
use serde_json::{Map, Value, json};

use super::presenter::blackout_date_json;
use super::{GRANULAR_MANAGE_COURSE_CONTENT, Outcome, authorize_course, find_course, local_id};
use crate::api::error::RecordError;
use crate::api::{ApiError, Call, Fallback, Param};
use crate::policy_flags::PolicyFlags;
use crate::routes::groups_collab::find_account;

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Course,
    Account,
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Index,
    Show,
    New,
    Create,
    Update,
    Destroy,
}

struct Context {
    kind: &'static str,
    id: i64,
    root_account_id: i64,
}

/// `require_context`, then `load_blackout_date`, then `authorized_action`.
pub(crate) async fn run(call: Call, kind: Kind, raw_context: String, raw_id: Option<String>, action: Action) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let (context, course) = match kind {
        Kind::Course => match find_course(&call, &raw_context).await? {
            Ok(c) => (Context { kind: "Course", id: c.id, root_account_id: c.root_account_id }, Some(c)),
            Err(res) => return Ok(res),
        },
        Kind::Account => match find_account(&call, &raw_context).await? {
            Ok(a) => {
                let root = if a.root_account_id == 0 { a.id } else { a.root_account_id };
                (Context { kind: "Account", id: a.id, root_account_id: root }, None)
            }
            Err(res) => return Ok(res),
        },
    };

    let row = match raw_id {
        Some(raw) => {
            let Some(id) = local_id(&raw)? else {
                return Ok(call.error(ApiError::NotFound));
            };
            match db::find(pool, context.kind, context.id, id).await? {
                Some(r) => Some(r),
                None => return Ok(call.error(ApiError::NotFound)),
            }
        }
        None => None,
    };

    let rights: &[&str] = match action {
        Action::Index | Action::Show | Action::New => GRANULAR_MANAGE_COURSE_CONTENT,
        Action::Create => &["manage_course_content_add"],
        Action::Update => &["manage_course_content_edit"],
        Action::Destroy => &["manage_course_content_delete"],
    };
    let denied = match &course {
        Some(c) => authorize_course(&call, c, rights).await?,
        None => authorize_account(&call, context.id, rights).await?,
    };
    if let Some(res) = denied {
        return Ok(res);
    }

    let now = call.ctx.clock.now_naive();
    match action {
        Action::Index => {
            let rows = db::for_context(pool, context.kind, context.id).await?;
            Ok(call.json(Value::Array(rows.iter().map(blackout_date_json).collect())))
        }
        Action::Show => Ok(call.json(json!({ "blackout_date": blackout_date_json(row.as_ref().unwrap()) }))),
        Action::New => Ok(call.json(json!({ "blackout_date": {
            "id": null, "context_type": context.kind, "context_id": context.id, "start_date": null,
            "end_date": null, "event_title": null, "created_at": null, "updated_at": null, "root_account_id": null,
        }}))),
        Action::Create => {
            let input = match permitted(&call)? {
                Ok(i) => i,
                Err(res) => return Ok(res),
            };
            let start = input.start_date.unwrap_or(None);
            let end = input.end_date.unwrap_or(None);
            let title = input.event_title.unwrap_or(None);
            let errors = validate(start, end, title.as_deref())?;
            if !errors.is_empty() {
                return Ok(call.error(ApiError::Json(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "success": false, "errors": full_messages(&errors) }),
                )));
            }
            let (Some(s), Some(e), Some(t)) = (start, end, title) else {
                unreachable!("validate rejects a missing start, end or title");
            };
            let created = db::insert(pool, context.kind, context.id, s, e, &t, context.root_account_id, now).await?;
            let mut res = call.json(json!({ "blackout_date": blackout_date_json(&created) }));
            *res.status_mut() = StatusCode::CREATED;
            Ok(res)
        }
        Action::Update => {
            let input = match permitted(&call).map_err(Fallback::after_write)? {
                Ok(i) => i,
                Err(res) => return Ok(res),
            };
            let old = row.unwrap();
            let start = input.start_date.unwrap_or(Some(old.start_date));
            let end = input.end_date.unwrap_or(Some(old.end_date));
            let title = input.event_title.clone().unwrap_or(Some(old.event_title.clone()));
            let errors = validate(start, end, title.as_deref()).map_err(Fallback::after_write)?;
            if !errors.is_empty() {
                return Ok(call.error(ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, json!(full_messages(&errors)))));
            }
            let (Some(s), Some(e), Some(t)) = (start, end, title) else {
                unreachable!("validate rejects a missing start, end or title");
            };
            let saved = if (s, e, t.as_str()) == (old.start_date, old.end_date, old.event_title.as_str()) {
                old
            } else {
                db::update(pool, old.id, s, e, &t, now).await?
            };
            Ok(call.json(json!({ "blackout_date": updated_json(&saved, &input) })))
        }
        Action::Destroy => {
            db::delete(pool, row.unwrap().id).await?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
    }
}

/// `permit(:start_date, :end_date, :event_title)` on one hash, each
/// attribute cast. Outer `None`: not given (or dropped, as a list or hash
/// is); inner `None`: given as nil, or cast to nil.
pub(super) struct Input {
    pub(super) start_date: Option<Option<NaiveDate>>,
    pub(super) end_date: Option<Option<NaiveDate>>,
    pub(super) event_title: Option<Option<String>>,
}

pub(super) fn cast_attrs(h: &Param) -> Result<Input, Fallback> {
    let given = |k: &str| h.get(k).filter(|v| !matches!(v, Param::List(_) | Param::Hash(_)));
    // `ActiveModel::Type::Date`: a string parses; anything else is nil
    let date = |k: &str| -> Result<Option<Option<NaiveDate>>, Fallback> {
        Ok(match given(k) {
            None => None,
            Some(Param::Str(s)) => Some(cast_date(s)?),
            // the Integer stays uncast and the INSERT raises PG::DatatypeMismatch
            Some(Param::Num(_)) => return Err(Fallback("blackout date as a number")),
            Some(_) => Some(None),
        })
    };
    let event_title = match given("event_title") {
        None => None,
        Some(Param::Null) => Some(None),
        Some(Param::Str(s)) => Some(Some(s.clone())),
        Some(Param::Bool(b)) => Some(Some(if *b { "t" } else { "f" }.to_string())),
        Some(Param::Num(n)) if n.bytes().all(|b| b.is_ascii_digit() || b == b'-') => Some(Some(n.clone())),
        Some(_) => return Err(Fallback("blackout date event_title as a float")),
    };
    Ok(Input { start_date: date("start_date")?, end_date: date("end_date")?, event_title })
}

/// `params.require(:blackout_date).permit(...)`.
fn permitted(call: &Call) -> Result<Result<Input, Response>, Fallback> {
    match call.params.require("blackout_date") {
        Ok(h @ Param::Hash(_)) => Ok(Ok(cast_attrs(h)?)),
        Ok(other) => Err(Fallback::raised(
            "NoMethodError",
            format!("undefined method 'permit' for {}", crate::api::raised::receiver(other)),
        )),
        Err(e) => Ok(Err(call.error(e))),
    }
}

/// ActiveModel's Date cast of a string.
fn cast_date(s: &str) -> Result<Option<NaiveDate>, Fallback> {
    Ok(crate::time_parse::date_cast(s)?)
}

/// `BlackoutDate`'s validations, in declaration order.
pub(super) fn validate(
    start: Option<NaiveDate>,
    end: Option<NaiveDate>,
    title: Option<&str>,
) -> Result<Vec<RecordError<'static>>, Fallback> {
    let mut errors: Vec<RecordError<'static>> = Vec::new();
    if start.is_none() {
        errors.push(("start_date", "can't be blank", "blank"));
    }
    if end.is_none() {
        errors.push(("end_date", "can't be blank", "blank"));
    }
    let len = title.map_or(0, |t| t.chars().count());
    if title.is_none_or(|t| t.chars().all(char::is_whitespace)) {
        errors.push(("event_title", "can't be blank", "blank"));
    }
    if len < 1 {
        errors.push(("event_title", "is too short (minimum is 1 character)", "too_short"));
    } else if len > 255 {
        errors.push(("event_title", "is too long (maximum is 255 characters)", "too_long"));
    }
    match (start, end) {
        // `end_date&.< start_date`
        (None, Some(_)) => return Err(Fallback::raised("ArgumentError", "comparison of Date with nil failed".to_string())),
        (Some(s), Some(e)) if e < s => {
            errors.push(("end_date", "can't be before start date", "can't be before start date"));
        }
        _ => {}
    }
    Ok(errors)
}

/// `errors.full_messages`.
fn full_messages(errors: &[RecordError]) -> Vec<String> {
    errors
        .iter()
        .map(|(attr, message, _)| {
            let human = match *attr {
                "start_date" => "Start date",
                "end_date" => "End date",
                _ => "Event title",
            };
            format!("{human} {message}")
        })
        .collect()
}

/// `as_json` after `update`: the attributes the update touched come first
/// (`context_id`, the permitted params given, `root_account_id`), then the
/// rest in column order.
fn updated_json(bd: &BlackoutDateRow, input: &Input) -> Value {
    let all = blackout_date_json(bd);
    let Value::Object(all) = all else { return all };
    let mut front = vec!["context_id"];
    if input.start_date.is_some() {
        front.push("start_date");
    }
    if input.end_date.is_some() {
        front.push("end_date");
    }
    if input.event_title.is_some() {
        front.push("event_title");
    }
    front.push("root_account_id");
    let mut out = Map::new();
    for k in &front {
        out.insert((*k).to_string(), all[*k].clone());
    }
    for (k, v) in all {
        if !front.contains(&k.as_str()) {
            out.insert(k, v);
        }
    }
    Value::Object(out)
}

/// `authorized_action(@account, @current_user, rights)`.
async fn authorize_account(call: &Call, account_id: i64, rights: &[&str]) -> Result<Option<Response>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(Some(call.error(ApiError::Unauthenticated)));
    };
    let me = UserId(login.user.id);
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let scope = Scope {
        users: vec![me],
        accounts: vec![AccountId(account_id), AccountId(site_admin)],
        courses: vec![],
    };
    let facts = load(pool, &scope).await?;
    let target = facts.accounts.get(&AccountId(account_id)).ok_or(Fallback::NOT_FOUND)?;
    let env = FlagEnv {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let now = call.ctx.clock.now_naive();
    let allowed = PolicyFlags::new(&call.ctx.app.flags)
        .settle(&env, |flags| {
            let p = Policy::new(&facts, flags, now);
            rights.iter().any(|r| p.grants(target, Some(me), r))
        })
        .await?;
    Ok((!allowed).then(|| call.error(ApiError::Unauthorized)))
}
