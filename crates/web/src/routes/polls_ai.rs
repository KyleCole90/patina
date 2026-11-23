//! Route group `polls-ai` (`rust/docs/route-groups.md`):
//! - `Polling::PollsController`, `Polling::PollChoicesController`,
//!   `Polling::PollSessionsController`, `Polling::PollSubmissionsController`
//! - `AiExperiencesController` (HTML pages + JSON API)
//! - `AiConversationsController` (`active_conversation`, `create`)
//! - `SmartSearchController` (`search`)

mod ai_experiences;
mod polling;
mod smart_search;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, header};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_db::PgPool;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env as FlagEnv, EvalError, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};

use crate::AppState;
use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(polling::routes())
        .merge(ai_experiences::routes())
        .merge(smart_search::routes())
}

pub(super) type Outcome = Result<Response, Fallback>;

/// Request environment shared across `polls-ai` handlers.
pub(super) struct Env<'a> {
    pub call: &'a Call,
    pub pool: &'a PgPool,
    pub site_admin: i64,
    pub user_id: i64,
}

impl<'a> Env<'a> {
    pub async fn new(call: &'a Call) -> Result<Result<Env<'a>, crate::api::ApiError>, Fallback> {
        let Some(login) = &call.ctx.login else {
            return Ok(Err(crate::api::ApiError::Unauthenticated));
        };
        if login.real.is_some() {
            return Err(Fallback("masquerading"));
        }
        let pool = call.ctx.app.db.default_pool();
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await?
            .ok_or(Fallback("Account.site_admin creation"))?
            .id;
        Ok(Ok(Env {
            call,
            pool,
            site_admin,
            user_id: login.user.id,
        }))
    }

    pub fn flag_env(&self) -> FlagEnv<'a> {
        FlagEnv {
            pool: self.pool,
            registry: &self.call.ctx.app.flags,
            site_admin_id: Some(self.site_admin),
            domain_root_account_id: Some(self.call.ctx.domain_root_account.id),
            local: self.call.ctx.app.test_mode,
        }
    }

    pub async fn course_feature_enabled(&self, course_id: i64, flag: &str) -> Result<bool, Fallback> {
        let env = self.flag_env();
        let Some(target) = Target::load(&env, ContextRef::Course(course_id))
            .await
            .map_err(eval_fallback)?
        else {
            return Ok(false);
        };
        env.feature_enabled(&target, flag).await.map_err(eval_fallback)
    }

    pub async fn course_grants(
        &self,
        course_id: i64,
        rights: &[&str],
    ) -> Result<Vec<bool>, Fallback> {
        let facts = load(
            self.pool,
            &Scope {
                users: vec![UserId(self.user_id)],
                accounts: vec![
                    AccountId(self.call.ctx.domain_root_account.id),
                    AccountId(self.site_admin),
                ],
                courses: vec![CourseId(course_id)],
            },
        )
        .await?;
        let Some(course) = facts.courses.get(&CourseId(course_id)) else {
            return Ok(vec![false; rights.len()]);
        };
        let env = self.flag_env();
        let mut pflags = PolicyFlags::new(env.registry);
        let now = self.call.ctx.clock.now_naive();
        let uid = Some(UserId(self.user_id));
        pflags
            .settle(&env, |flags| {
                let policy = Policy::new(&facts, flags, now);
                rights.iter().map(|r| policy.grants(course, uid, r)).collect()
            })
            .await
            .map_err(eval_fallback)
    }

    pub async fn any_course_grants(
        &self,
        course_ids: &[i64],
        right: &str,
    ) -> Result<bool, Fallback> {
        if course_ids.is_empty() {
            return Ok(false);
        }
        let facts = load(
            self.pool,
            &Scope {
                users: vec![UserId(self.user_id)],
                accounts: vec![
                    AccountId(self.call.ctx.domain_root_account.id),
                    AccountId(self.site_admin),
                ],
                courses: course_ids.iter().copied().map(CourseId).collect(),
            },
        )
        .await?;
        let env = self.flag_env();
        let mut pflags = PolicyFlags::new(env.registry);
        let now = self.call.ctx.clock.now_naive();
        let uid = Some(UserId(self.user_id));
        pflags
            .settle(&env, |flags| {
                let policy = Policy::new(&facts, flags, now);
                course_ids.iter().any(|cid| {
                    facts
                        .courses
                        .get(&CourseId(*cid))
                        .is_some_and(|c| policy.grants(c, uid, right))
                })
            })
            .await
            .map_err(eval_fallback)
    }

    /// `course.grants_right?(user, :read) && (section.nil? || section.grants_right?(user, :read))`
    pub async fn course_and_section_visible(
        &self,
        course_id: i64,
        course_section_id: Option<i64>,
    ) -> Result<bool, Fallback> {
        let mut scope = GroupScope {
            users: vec![UserId(self.user_id)],
            accounts: vec![
                AccountId(self.call.ctx.domain_root_account.id),
                AccountId(self.site_admin),
            ],
            courses: vec![CourseId(course_id)],
            ..GroupScope::default()
        };
        if let Some(sid) = course_section_id {
            scope.course_sections.push(sid);
        }
        let facts = load_groups(self.pool, &scope).await?;
        let Some(course) = facts.courses.get(&CourseId(course_id)) else {
            return Ok(false);
        };
        let env = self.flag_env();
        let mut pflags = PolicyFlags::new(env.registry);
        let now = self.call.ctx.clock.now_naive();
        let uid = Some(UserId(self.user_id));
        pflags
            .settle(&env, |flags| {
                let policy = Policy::new(&facts, flags, now);
                if !policy.grants(course, uid, "read") {
                    return false;
                }
                match course_section_id {
                    None => true,
                    Some(sid) => facts
                        .group_facts
                        .course_sections
                        .get(&sid)
                        .is_some_and(|s| policy.grants(s, uid, "read")),
                }
            })
            .await
            .map_err(eval_fallback)
    }

    pub fn is_token_auth(&self) -> bool {
        self.call
            .ctx
            .login
            .as_ref()
            .is_some_and(|l| matches!(l.source, crate::Source::Token(_)))
    }
}

pub(super) fn eval_fallback(e: EvalError) -> Fallback {
    match e {
        EvalError::Unported(what) => Fallback(what),
        EvalError::Db(e) => {
            tracing::error!("polls-ai flags: {e}");
            Fallback("database error")
        }
    }
}

pub(super) fn parse_id(raw: &str) -> Result<i64, Fallback> {
    let Some(id) = GlobalId::parse(raw) else {
        return Err(Fallback("non-numeric id"));
    };
    if id.shard() != 0 {
        return Err(Fallback("cross-shard id"));
    }
    Ok(id.0)
}

pub(super) fn accepts_jsonapi(req: &Request) -> bool {
    req.headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/vnd.api+json"))
}

pub(super) fn wants_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    let accept = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let json_pos = accept.match_indices("application/json").find_map(|(i, m)| {
        let next = accept.as_bytes().get(i + m.len()).copied();
        (next != Some(b'+')).then_some(i)
    });
    if let Some(jp) = json_pos {
        match accept.find("text/html") {
            Some(hp) => jp < hp,
            None => true,
        }
    } else {
        false
    }
}

pub(super) fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

/// `ApplicationController#cache_buster`: sets `Pragma: no-cache` and
/// `Cache-Control: no-store` on non-API, non-XHR responses.
pub(super) fn apply_cache_buster(mut res: Response, xhr: bool, api: bool) -> Response {
    if !xhr && !api {
        let h = res.headers_mut();
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

/// Returns `true` if `llm_conversation_base_url` is configured in `settings`.
pub(super) async fn llm_base_url_configured(pool: &PgPool) -> Result<bool, Fallback> {
    Ok(canvas_db::settings::get(pool, "llm_conversation_base_url")
        .await?
        .is_some())
}

pub(super) fn format_time(dt: chrono::NaiveDateTime) -> String {
    crate::api::json::time(chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(
        dt,
        chrono::Utc,
    ))
}

pub(super) fn parse_bool_param(p: &crate::api::Param) -> bool {
    match p {
        crate::api::Param::Bool(b) => *b,
        other => match other.text().map(str::to_ascii_lowercase).as_deref() {
            None => false,
            Some("yes" | "y" | "true" | "t" | "on" | "1") => true,
            Some("no" | "n" | "false" | "f" | "off" | "0" | "") => false,
            Some(s) => crate::api::paginate::ruby_to_i(s) != 0,
        },
    }
}

pub(super) fn is_blank_param(p: Option<&crate::api::Param>) -> bool {
    match p {
        None | Some(crate::api::Param::Null) => true,
        Some(crate::api::Param::Str(s)) => s.trim().is_empty(),
        Some(crate::api::Param::Bool(false)) => true,
        Some(crate::api::Param::List(v)) => v.is_empty(),
        Some(crate::api::Param::Hash(h)) => h.is_empty(),
        _ => false,
    }
}
