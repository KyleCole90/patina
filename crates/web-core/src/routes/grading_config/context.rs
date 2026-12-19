//! The part of `routes::grading_config::context` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/grading_config/context.rs.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::grading_config_rows::{self as rows, Account, Course};
use serde_json::json;

use crate::api::{ApiError, Call, Fallback};

pub enum Kind {
    Course(Course),
    Account(Account),
}

/// `@context`: a course or account, with its account chain (the course's
/// account first, or the account itself first).
pub struct Context {
    pub kind: Kind,
    pub chain: Vec<Account>,
}

impl Context {
    pub fn id(&self) -> i64 {
        match &self.kind {
            Kind::Course(c) => c.id,
            Kind::Account(a) => a.id,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self.kind {
            Kind::Course(_) => "Course",
            Kind::Account(_) => "Account",
        }
    }

    pub fn asset_string(&self) -> String {
        match self.kind {
            Kind::Course(_) => format!("course_{}", self.id()),
            Kind::Account(_) => format!("account_{}", self.id()),
        }
    }

    pub fn name(&self) -> Option<&str> {
        match &self.kind {
            Kind::Course(c) => c.name.as_deref(),
            Kind::Account(a) => a.name.as_deref(),
        }
    }

    pub fn grading_standard_id(&self) -> Option<i64> {
        match &self.kind {
            Kind::Course(c) => c.grading_standard_id,
            Kind::Account(a) => a.grading_standard_id,
        }
    }

    /// `[context.asset_string] + Account.all_accounts_for(context)`, uniq.
    pub fn context_codes(&self) -> Vec<String> {
        let mut codes = vec![self.asset_string()];
        for a in &self.chain {
            let code = format!("account_{}", a.id);
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        codes
    }

    /// The resolved I18n locale for this request and context, defaulting to `"en"`.
    pub async fn locale(&self, call: &Call) -> Result<String, Fallback> {
        let course = match &self.kind {
            Kind::Course(c) => Some((c.locale.as_deref(), c.account_id)),
            Kind::Account(a) => Some((None, a.id)),
        };
        Ok(crate::api::locale::settled_locale(call, course).await?.unwrap_or_else(|| "en".to_string()))
    }

    /// No locale anywhere `assign_localizer` would look, so translated
    /// strings come out in English.
    pub async fn english(&self, call: &Call) -> Result<bool, Fallback> {
        let course_locale = matches!(&self.kind, Kind::Course(c) if c.locale.is_some());
        if course_locale || self.chain.iter().any(|a| a.default_locale.is_some()) {
            return Ok(false);
        }
        let root = rows::account(call.ctx.app.db.default_pool(), call.ctx.domain_root_account.id).await?;
        if root.is_some_and(|r| r.default_locale.is_some()) {
            return Ok(false);
        }
        if let Some(login) = &call.ctx.login {
            let pool = call.ctx.app.db.default_pool();
            let profile = canvas_db::users::profile(pool, login.user.id).await?;
            if profile.is_none_or(|p| p.locale.is_some()) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

pub enum Which {
    Course,
    Account,
}

/// `get_context` on `params[:course_id]` or `params[:account_id]`:
/// `Ok(None)` is the `RecordNotFound` Rails answers 404 for.
pub async fn load_context(call: &Call, which: Which, raw: &str) -> Result<Option<Context>, Fallback> {
    if !call.ctx.api {
        // a page route's segment: a dot is Rails' routing 404
        crate::api::format::segment(raw)?;
    }
    let id = match which {
        Which::Course => crate::api::find::course_id(call, raw).await?,
        Which::Account => crate::api::find::account_id(&call.ctx, raw).await?,
    };
    let Some(id) = id else {
        return Ok(None);
    };
    let pool = call.ctx.app.db.default_pool();
    match which {
        Which::Course => {
            let Some(course) = rows::course(pool, id).await? else {
                return Ok(None);
            };
            if course.workflow_state == "deleted" && !crate::api::find::includes_deleted_courses(&call.ctx) {
                return Ok(None);
            }
            let chain = rows::account_chain(pool, course.account_id).await?;
            Ok(Some(Context { kind: Kind::Course(course), chain }))
        }
        Which::Account => {
            let chain = rows::account_chain(pool, id).await?;
            let Some(account) = chain.first().cloned() else {
                return Ok(None);
            };
            if account.workflow_state == "deleted" {
                return Ok(None);
            }
            Ok(Some(Context { kind: Kind::Account(account), chain }))
        }
    }
}

/// `render_json_unauthorized`: 403 with a user, else 401 (with
/// `WWW-Authenticate` on an API request). Its callers are before_actions
/// (`require_user`, `check_read_rights`, `require_manage_grades_for_course`),
/// so the chain halts.
pub fn render_json_unauthorized(call: &Call) -> Response {
    crate::session_sync::Filters::Halted.mark(json_unauthorized_body(call))
}

fn json_unauthorized_body(call: &Call) -> Response {
    if call.ctx.login.is_some() {
        return call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({"status": "unauthorized", "errors": [{"message": "user not authorized to perform that action"}]}),
        ));
    }
    let mut res = call.error(ApiError::Json(
        StatusCode::UNAUTHORIZED,
        json!({"status": "unauthenticated", "errors": [{"message": "user authorization required"}]}),
    ));
    if call.ctx.api {
        res.headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"canvas-lms\""));
    }
    res
}
