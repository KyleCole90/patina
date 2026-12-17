//! The part of `routes::discussions` other areas use; the rest is in
//! rust/crates/web-discussions/src/routes/discussions.rs.

pub mod announcements;
pub use announcements::{queue_topic_scan, topic_checker_enabled};
pub mod edit_page;
pub mod llm_summary;
pub mod module_action;
pub mod entry_create;
pub mod topic_stream;
pub mod entries;
pub mod pages;
pub mod topics;
pub use topics::{plan_subtopics, unlocked_stream_users, clear_topic_stream_items, duplicate_topic_rows, enqueue_observer_alerts, schedule_copy_delayed_post};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::discussions_store::GroupRow;
use canvas_db::serializer_rows as sdb;
use canvas_flags::Env;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::files_facts::{self, FilesScope};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::Policy;
use canvas_serializers::discussion::ContextKind;
use canvas_serializers::{Rows, View};
use chrono::NaiveDateTime;
use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

pub enum ResolvedContext {
    Course(sdb::Course),
    Group(GroupRow),
}

impl ResolvedContext {
    pub fn kind(&self) -> ContextKind {
        match self {
            ResolvedContext::Course(c) => ContextKind::Course(c.id),
            ResolvedContext::Group(g) => ContextKind::Group(g.id),
        }
    }

    pub fn context_type(&self) -> &'static str {
        match self {
            ResolvedContext::Course(_) => "Course",
            ResolvedContext::Group(_) => "Group",
        }
    }

    pub fn id(&self) -> i64 {
        match self {
            ResolvedContext::Course(c) => c.id,
            ResolvedContext::Group(g) => g.id,
        }
    }

    pub fn api_prefix(&self) -> String {
        match self {
            ResolvedContext::Course(c) => format!("/api/v1/courses/{}", crate::shard::to_param(c.id)),
            ResolvedContext::Group(g) => format!("/api/v1/groups/{}", crate::shard::to_param(g.id)),
        }
    }
}

pub struct DiscPerm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
    /// `Time.zone`, for the lock explanations the serializers print.
    pub zone: crate::routes::calendar::tz::CalTz,
}

impl<'a> DiscPerm<'a> {
    pub async fn load(
        call: &'a Call,
        scope: &GroupScope,
        cw: &CourseworkScope,
        files: &FilesScope,
    ) -> Result<DiscPerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        let mut facts = if !files.attachments.is_empty() || !files.folders.is_empty() {
            let mut fscope = files.clone();
            fscope.users.extend(scope.users.iter().copied());
            fscope.accounts.extend(scope.accounts.iter().copied());
            fscope.courses.extend(scope.courses.iter().copied());
            fscope.groups.extend(scope.groups.iter().copied());
            files_facts::load_files(pool, &fscope).await?
        } else {
            load_groups(pool, &scope).await?
        };
        coursework_facts::load(pool, &mut facts, cw).await?;
        if !cw.discussion_topics.is_empty() && !scope.courses.is_empty() {
            let items: Vec<(&str, i64)> = cw
                .discussion_topics
                .iter()
                .map(|&id| ("DiscussionTopic", id))
                .collect();
            facts.wiki.module_locks = canvas_policy::module_lock::load_module_locks(
                pool,
                &items,
                &scope.users,
            )
            .await?;
        }
        Ok(DiscPerm {
            zone: crate::time_parse::request_zone(&call.ctx).await?,
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now, zone) = (&self.facts, self.now, &self.zone);
        Ok(self
            .flags
            .settle(&self.env, |features| {
                canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(zone), || {
                    ask(&Policy::new(facts, features, now))
                })
            })
            .await?)
    }
}

pub fn context_base_scope(ctx: &ResolvedContext, me: Option<i64>) -> GroupScope {
    let mut scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        ..GroupScope::default()
    };
    match ctx {
        ResolvedContext::Course(c) => {
            scope.courses.push(CourseId(c.id));
            scope.accounts.extend([AccountId(c.account_id), AccountId(c.root_account_id)]);
        }
        ResolvedContext::Group(g) => {
            scope.groups.push(g.id);
            scope.accounts.extend([AccountId(g.account_id), AccountId(g.root_account_id)]);
            if g.context_type == "Course" {
                scope.courses.push(CourseId(g.context_id));
            } else if g.context_type == "Account" {
                scope.accounts.push(AccountId(g.context_id));
            }
        }
    }
    scope
}

pub fn view<'v>(call: &'v Call, p: &'v Policy<'v>, rows: &'v Rows) -> View<'v> {
    View {
        p,
        rows,
        viewer: call.ctx.login.as_ref().map(|l| l.user.id),
        domain_root: call.ctx.domain_root_account.id,
        origin: &call.origin,
    }
}

pub use crate::security_yml::assignment_key as jwt_encryption_key;

pub fn encryption_key(call: &Call) -> Result<&str, Fallback> {
    Ok(call.ctx.app.encryption_keys.current())
}

pub fn no_content() -> Response {
    let mut res = Response::new(axum::body::Body::empty());
    *res.status_mut() = StatusCode::NO_CONTENT;
    res
}
