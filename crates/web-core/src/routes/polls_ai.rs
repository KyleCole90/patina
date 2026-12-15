//! The part of `routes::polls_ai` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/polls_ai.rs.

use canvas_db::PgPool;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env as FlagEnv, EvalError, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

/// Request environment shared across `polls-ai` handlers.
pub struct Env<'a> {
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
        let pool = call.ctx.app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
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
}

pub fn eval_fallback(e: EvalError) -> Fallback {
    crate::api::raised::db_err(e)
}
