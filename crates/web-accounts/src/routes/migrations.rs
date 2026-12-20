//! The `migrations` route group:
//! - `ContentMigrationsController` (`/api/v1/{courses,accounts,groups,users}/:id/content_migrations*`)
//! - `ContentImportsController` (`/api/v1/courses/:course_id/course_copy*`)
//! - `MigrationIssuesController` (`/api/v1/{courses,accounts,groups,users}/:id/content_migrations/:cm_id/migration_issues*`)
//! - `ContentExportsApiController` & `ContentExportsController` (`/api/v1/{courses,groups,users}/:id/content_exports*`, `/api/v1/courses/:id/content_list`, `/courses/:id/content_exports*`)
//! - `MasterCourses::MasterTemplatesController` (`/api/v1/courses/:id/blueprint_templates/*`, `/api/v1/courses/:id/blueprint_subscriptions*`)
//! - `EpubExportsController` (`/api/v1/epub_exports`, `/api/v1/courses/:id/epub_exports*`)

pub use canvas_web_core::routes::migrations::*;
mod content_exports;
mod content_imports;
mod content_migrations;
pub use content_migrations::asset_mapping;
mod content_shares;
mod epub_exports;
mod exports_page;
mod import_page;
mod master_courses;
mod migration_issues;
mod user_exports_page;
mod web_zip_exports;

use axum::Router;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_core::yaml;
use canvas_core::yaml::RubyValue;
use canvas_db::migrations_rows as db;
use canvas_db::migrations_rows::MigrationCourseRow;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Page, Param};

pub type Outcome = Result<Response, Fallback>;

pub(crate) const GRANULAR_MANAGE_COURSE_CONTENT: &[&str] = &[
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

pub(crate) const GRANULAR_FILE_PERMS: &[&str] = &[
    "manage_files_add",
    "manage_files_edit",
    "manage_files_delete",
];

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(content_migrations::routes())
        .merge(content_imports::routes())
        .merge(migration_issues::routes())
        .merge(content_exports::routes())
        .merge(master_courses::routes())
        .merge(epub_exports::routes())
        .merge(web_zip_exports::routes())
        .merge(content_shares::routes())
        .merge(import_page::routes())
}

pub(crate) fn require_user(call: &Call) -> Result<Option<Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Some(crate::session_sync::Filters::Halted.mark(call.error(ApiError::Unauthenticated)))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback::LOGIN_REQUIRED),
        Some(_) => Ok(None),
    }
}

pub(crate) fn unauthorized(call: &Call) -> Response {
    if call.ctx.login.is_some() {
        call.error(ApiError::Unauthorized)
    } else {
        let mut res = call.error(ApiError::Unauthenticated);
        let h = res.headers_mut();
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res
    }
}

pub(crate) fn not_found(call: &Call) -> Response {
    call.error(ApiError::NotFound)
}

pub(crate) fn bad_request_msg(call: &Call, msg: impl Into<String>) -> Response {
    call.error(ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!({ "message": msg.into() }),
    ))
}

/// An API action's `render status: ...` with no JSON template:
/// `ActionView::MissingTemplate`, rescued at :info by
/// `rescue_expected_error_type`, so `rescue_action_in_api` adds no report id.
pub(crate) fn missing_template_api(call: &Call) -> Response {
    let body = json!({ "errors": [{ "message": "An error occurred.", "error_code": "internal_server_error" }] });
    call.error(ApiError::Json(StatusCode::INTERNAL_SERVER_ERROR, body))
}

pub(crate) fn strip_json(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

/// `scope.find(params[...])`'s id: [`crate::api::find::NO_ROW`] when no row
/// can match.
pub(crate) fn find_param(raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::find_id(strip_json(raw))?.unwrap_or(crate::api::find::NO_ROW))
}

/// `scope.where(id: params[...])`'s id: [`crate::api::find::NO_ROW`] when no
/// row can match.
pub(crate) fn where_param(raw: &str) -> i64 {
    crate::api::find::where_id(strip_json(raw)).unwrap_or(crate::api::find::NO_ROW)
}

pub(crate) async fn resolve_course(
    call: &Call,
    raw: &str,
) -> Result<Option<MigrationCourseRow>, Fallback> {
    // `api_find(Course, raw)`
    let Some(id) = crate::api::find::course_id(call, strip_json(raw)).await? else {
        return Ok(None);
    };
    Ok(db::course_by_id(call.ctx.app.db.default_pool(), id).await?)
}

pub(crate) fn param_to_boolean(p: Option<&Param>) -> bool {
    match p {
        Some(Param::Bool(b)) => *b,
        Some(Param::Str(s)) | Some(Param::Num(s)) => value_to_boolean(Some(s)),
        _ => false,
    }
}

pub(crate) fn param_to_json(p: &Param) -> Value {
    match p {
        Param::Str(s) => Value::String(s.clone()),
        Param::Num(s) => s
            .parse::<i64>()
            .map(Value::from)
            .or_else(|_| s.parse::<f64>().map(Value::from))
            .unwrap_or_else(|_| Value::String(s.clone())),
        Param::Bool(b) => Value::Bool(*b),
        Param::Null => Value::Null,
        Param::List(list) => Value::Array(list.iter().map(param_to_json).collect()),
        Param::Hash(h) => Value::Object(
            h.iter()
                .map(|(k, v)| (k.clone(), param_to_json(v)))
                .collect(),
        ),
    }
}

pub(crate) fn page_bounds(call: &Call) -> Result<(i64, i64), Response> {
    let Some(page) = Page::from_params(&call.params, 0) else {
        return Err(not_found(call));
    };
    let offset = (page.current - 1)
        .saturating_mul(i128::from(page.per_page))
        .min(i128::from(i64::MAX)) as i64;
    Ok((page.per_page, offset))
}

pub(crate) fn with_links(call: &Call, res: Response, url: &str, total: i64) -> Response {
    let Some(page) = Page::from_params(&call.params, total.max(0) as usize) else {
        return res;
    };
    let link = page.link_header(url, &call.params);
    crate::api::with_link(res, &link)
}

// ---------------------------------------------------------------------------
// Context abstraction (Course / Account / Group / User)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) enum MigContext {
    Course(MigrationCourseRow),
    Account(db::MigrationAccountRow),
    Group(db::MigrationGroupRow),
    User(db::MigrationUserRow),
}

impl MigContext {
    pub fn context_type(&self) -> &'static str {
        match self {
            MigContext::Course(_) => "Course",
            MigContext::Account(_) => "Account",
            MigContext::Group(_) => "Group",
            MigContext::User(_) => "User",
        }
    }

    pub fn id(&self) -> i64 {
        match self {
            MigContext::Course(c) => c.id,
            MigContext::Account(a) => a.id,
            MigContext::Group(g) => g.id,
            MigContext::User(u) => u.id,
        }
    }

    pub fn root_account_id(&self) -> i64 {
        match self {
            MigContext::Course(c) => c.root_account_id,
            MigContext::Account(a) => a.root_account_id.unwrap_or(a.id),
            MigContext::Group(g) => g.root_account_id.unwrap_or(0),
            MigContext::User(_) => 0,
        }
    }

    pub fn api_prefix(&self) -> &'static str {
        match self {
            MigContext::Course(_) => "courses",
            MigContext::Account(_) => "accounts",
            MigContext::Group(_) => "groups",
            MigContext::User(_) => "users",
        }
    }

    pub fn add_to_scope(&self, scope: &mut GroupScope) {
        match self {
            MigContext::Course(c) => {
                scope.courses.push(CourseId(c.id));
                scope.accounts.push(AccountId(c.account_id));
                scope.accounts.push(AccountId(c.root_account_id));
            }
            MigContext::Account(a) => {
                scope.accounts.push(AccountId(a.id));
                if let Some(ra) = a.root_account_id {
                    scope.accounts.push(AccountId(ra));
                }
            }
            MigContext::Group(g) => {
                scope.groups.push(g.id);
                if let Some(ra) = g.root_account_id {
                    scope.accounts.push(AccountId(ra));
                }
            }
            MigContext::User(u) => {
                scope.users.push(UserId(u.id));
            }
        }
    }

    pub fn grants_any(&self, p: &Policy, me: Option<UserId>, rights: &[&str]) -> bool {
        match self {
            MigContext::Course(c) => {
                let Some(row) = p.facts.courses.get(&CourseId(c.id)) else {
                    return false;
                };
                rights.iter().any(|r| p.grants(row, me, r))
            }
            MigContext::Account(a) => {
                if !p.facts.accounts.contains_key(&AccountId(a.id)) {
                    return false;
                }
                let row = p.account(AccountId(a.id));
                rights.iter().any(|r| p.grants(row, me, r))
            }
            MigContext::Group(g) => {
                let Some(row) = p.facts.group_facts.groups.get(&g.id) else {
                    return false;
                };
                rights.iter().any(|r| p.grants(row, me, r))
            }
            MigContext::User(u) => {
                let Some(row) = p.facts.users.get(&UserId(u.id)) else {
                    return false;
                };
                rights.iter().any(|r| p.grants(row, me, r))
            }
        }
    }

    pub fn grants(&self, p: &Policy, me: Option<UserId>, right: &str) -> bool {
        self.grants_any(p, me, &[right])
    }
}

pub(crate) async fn load_context(
    call: &Call,
    kind: &str,
    raw_id: &str,
) -> Result<Option<MigContext>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    match kind {
        "Course" => Ok(resolve_course(call, raw_id)
            .await?
            .filter(|c| c.workflow_state != "deleted")
            .map(MigContext::Course)),
        "Account" => {
            let Some(id) = crate::api::find::account_id(&call.ctx, strip_json(raw_id)).await? else {
                return Ok(None);
            };
            Ok(db::account_by_id(pool, id)
                .await?
                .filter(|a| a.workflow_state != "deleted")
                .map(MigContext::Account))
        }
        "Group" => {
            let Some(id) = crate::api::find::group_id(&call.ctx, strip_json(raw_id)).await? else {
                return Ok(None);
            };
            Ok(db::group_by_id(pool, id)
                .await?
                .filter(|g| g.workflow_state != "deleted")
                .map(MigContext::Group))
        }
        "User" => {
            let root = call.ctx.domain_root_account.id;
            let Some(id) = crate::api::find::user_id(pool, root, me, strip_json(raw_id)).await? else {
                return Ok(None);
            };
            Ok(db::user_by_id(pool, id)
                .await?
                .filter(|u| u.workflow_state != "deleted")
                .map(MigContext::User))
        }
        _ => Ok(None),
    }
}

pub(crate) fn generate_uuid() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub(crate) fn hash_set_sym(entries: &mut Vec<(RubyValue, RubyValue)>, key: &str, val: RubyValue) {
    for (k, v) in entries.iter_mut() {
        let matches = matches!(k, RubyValue::Str(s) | RubyValue::Symbol(s) if s == key);
        if matches {
            *v = val;
            return;
        }
    }
    entries.push((RubyValue::Symbol(key.into()), val));
}

pub(crate) fn hash_remove(entries: &mut Vec<(RubyValue, RubyValue)>, key: &str) {
    entries.retain(|(k, _)| !matches!(k, RubyValue::Str(s) | RubyValue::Symbol(s) if s == key));
}

pub(crate) fn encode_sym_hash(entries: Vec<(RubyValue, RubyValue)>) -> String {
    yaml::encode_ruby(&RubyValue::Hash(entries))
}
