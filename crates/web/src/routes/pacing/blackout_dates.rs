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
                    json!({ "success": false, "errors": errors }),
                )));
            }
            let (Some(s), Some(e), Some(t)) = (start, end, title) else {
                return Err(Fallback("blackout_date validation"));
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
                return Ok(call.error(ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, json!(errors))));
            }
            let (Some(s), Some(e), Some(t)) = (start, end, title) else {
                return Err(Fallback::after_write(Fallback("blackout_date validation")));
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

/// `params.require(:blackout_date).permit(:start_date, :end_date, :event_title)`.
/// Outer `None`: not given; inner `None`: given as nil (or cast to nil).
struct Input {
    start_date: Option<Option<NaiveDate>>,
    end_date: Option<Option<NaiveDate>>,
    event_title: Option<Option<String>>,
}

fn permitted(call: &Call) -> Result<Result<Input, Response>, Fallback> {
    let missing = || {
        Ok(Err(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": "blackout_date is missing" }] }),
        ))))
    };
    let h = match call.params.value("blackout_date") {
        None | Some(Param::Null) => return missing(),
        Some(Param::Str(s)) if s.is_empty() => return missing(),
        Some(Param::Hash(h)) if h.is_empty() => return missing(),
        Some(Param::Hash(h)) => h,
        Some(_) => return Err(Fallback("non-hash blackout_date param")),
    };
    let date = |k: &str| -> Result<Option<Option<NaiveDate>>, Fallback> {
        match h.get(k) {
            None => Ok(None),
            Some(Param::Null) => Ok(Some(None)),
            Some(Param::Str(s)) => Ok(Some(cast_date(s)?)),
            Some(_) => Err(Fallback("non-string blackout date")),
        }
    };
    let event_title = match h.get("event_title") {
        None => None,
        Some(Param::Null) => Some(None),
        Some(Param::Str(s) | Param::Num(s)) => Some(Some(s.clone())),
        Some(_) => return Err(Fallback("non-string event_title")),
    };
    Ok(Ok(Input { start_date: date("start_date")?, end_date: date("end_date")?, event_title }))
}

/// ActiveModel's Date cast of a string: `YYYY-MM-DD` (nil when not a real
/// date), blank as nil, an ISO time by its date part. Anything else goes
/// through `Date._parse`, which isn't ported.
fn cast_date(s: &str) -> Result<Option<NaiveDate>, Fallback> {
    if s.trim().is_empty() {
        return Ok(None);
    }
    let b = s.as_bytes();
    let iso = b.len() >= 10
        && b[..10].iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() });
    if !iso {
        return Err(Fallback("blackout date in a non-ISO format"));
    }
    if b.len() == 10 {
        return Ok(NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
    }
    if b[10] != b'T' {
        return Err(Fallback("blackout date in a non-ISO format"));
    }
    NaiveDate::parse_from_str(&s[..10], "%Y-%m-%d")
        .map(Some)
        .map_err(|_| Fallback("blackout date in a non-ISO format"))
}

/// `BlackoutDate`'s validations, in declaration order, as `full_messages`.
fn validate(start: Option<NaiveDate>, end: Option<NaiveDate>, title: Option<&str>) -> Result<Vec<&'static str>, Fallback> {
    let mut errors = Vec::new();
    if start.is_none() {
        errors.push("Start date can't be blank");
    }
    if end.is_none() {
        errors.push("End date can't be blank");
    }
    let len = title.map_or(0, |t| t.chars().count());
    if title.is_none_or(|t| t.trim().is_empty()) {
        errors.push("Event title can't be blank");
    }
    if len < 1 {
        errors.push("Event title is too short (minimum is 1 character)");
    } else if len > 255 {
        errors.push("Event title is too long (maximum is 255 characters)");
    }
    match (start, end) {
        // `end_date&.< start_date` raises on a nil start_date: Rails answers 500.
        (None, Some(_)) => return Err(Fallback("blackout date compared with a nil start_date")),
        (Some(s), Some(e)) if e < s => errors.push("End date can't be before start date"),
        _ => {}
    }
    Ok(errors)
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
    let target = facts.accounts.get(&AccountId(account_id)).ok_or(Fallback("account facts"))?;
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
