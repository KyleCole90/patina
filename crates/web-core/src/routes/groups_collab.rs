//! The part of `routes::groups_collab` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/groups_collab.rs.

pub mod bbb;
pub mod wimba;
pub mod before;
pub mod collab_conf;
pub mod collab_conf_html;
pub mod conf_extra;
pub mod conf_join;
pub mod conf_writes;
pub mod inflect;
pub mod memberships;
pub use memberships::{due_date_assignments, remove_membership};
pub mod pages;
use axum::extract::Request;
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::groups_collab_store as gdb;
use canvas_db::groups_collab_store::{AccountContextRow, CourseContextRow, GroupRow};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::group::{GroupJsonOpts, GroupNeed, GroupRows, group_json};
use canvas_serializers::{Rows, Unported};
use serde_json::{Map, Value};

use super::courses::{Perm, english, require_user, view};
use crate::AppState;
use crate::api::{ApiError, Call, Fallback};
use crate::proxy;

pub const GRANULAR_MANAGE_TAGS: &[&str] = &[
    "manage_tags_add",
    "manage_tags_manage",
    "manage_tags_delete",
];

#[derive(Clone, Debug)]
pub enum ContextObj {
    Course(CourseContextRow),
    Account(AccountContextRow),
}

impl ContextObj {
    pub fn kind(&self) -> &'static str {
        match self {
            ContextObj::Course(_) => "Course",
            ContextObj::Account(_) => "Account",
        }
    }

    pub fn id(&self) -> i64 {
        match self {
            ContextObj::Course(c) => c.id,
            ContextObj::Account(a) => a.id,
        }
    }

    pub fn account_id(&self) -> i64 {
        match self {
            ContextObj::Course(c) => c.account_id,
            ContextObj::Account(a) => a.id,
        }
    }

    pub fn root_account_id(&self) -> i64 {
        match self {
            ContextObj::Course(c) => c.root_account_id,
            ContextObj::Account(a) => {
                if a.root_account_id == 0 {
                    a.id
                } else {
                    a.root_account_id
                }
            }
        }
    }

    pub fn as_course(&self) -> Option<&CourseContextRow> {
        match self {
            ContextObj::Course(c) => Some(c),
            ContextObj::Account(_) => None,
        }
    }

    pub fn grants_any(&self, p: &Policy<'_>, user: Option<UserId>, rights: &[&str]) -> bool {
        match self {
            ContextObj::Course(c) => {
                let row = &p.facts.courses[&CourseId(c.id)];
                rights.iter().any(|r| p.grants(row, user, r))
            }
            ContextObj::Account(a) => {
                let row = p.account(AccountId(a.id));
                rights.iter().any(|r| p.grants(row, user, r))
            }
        }
    }

    pub fn grants(&self, p: &Policy<'_>, user: Option<UserId>, right: &str) -> bool {
        self.grants_any(p, user, &[right])
    }

    pub fn scope(&self, viewer: Option<i64>) -> GroupScope {
        let mut s = GroupScope {
            users: viewer.map(UserId).into_iter().collect(),
            ..Default::default()
        };
        match self {
            ContextObj::Course(c) => s.courses.push(CourseId(c.id)),
            ContextObj::Account(a) => s.accounts.push(AccountId(a.id)),
        }
        s
    }
}

/// Strips a trailing `.json` or `.csv` format extension from a final path segment.
pub fn strip_ext(raw: &str) -> (&str, Option<&str>) {
    if let Some(stem) = raw.strip_suffix(".json") {
        (stem, Some("json"))
    } else if let Some(stem) = raw.strip_suffix(".csv") {
        (stem, Some("csv"))
    } else {
        (raw, None)
    }
}

pub fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    let _ = getrandom::fill(&mut bytes);
    u64::from_le_bytes(bytes)
}

pub fn viewer_id(call: &Call) -> Option<i64> {
    call.ctx.login.as_ref().map(|l| l.user.id)
}

pub fn is_token_request(call: &Call) -> bool {
    call.ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, crate::Source::Token(_)))
}

pub async fn find_course(call: &Call, raw: &str) -> Result<Result<CourseContextRow, Response>, Fallback> {
    let (raw, _) = strip_ext(raw);
    let pool = call.ctx.app.db.default_pool();
    let course = match crate::api::find::course_id(call, raw).await? {
        Some(id) => gdb::find_course(pool, id).await?,
        None => None,
    };
    let Some(c) = course else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if c.workflow_state == "deleted" && !crate::api::find::includes_deleted_courses(&call.ctx) {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    Ok(Ok(c))
}

pub async fn find_account(call: &Call, raw: &str) -> Result<Result<AccountContextRow, Response>, Fallback> {
    let (raw, _) = strip_ext(raw);
    let pool = call.ctx.app.db.default_pool();
    let acc = match crate::api::find::account_id(&call.ctx, raw).await? {
        Some(id) => gdb::find_account(pool, id).await?,
        None => None,
    };
    let Some(a) = acc.filter(|a| a.workflow_state != "deleted") else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    Ok(Ok(a))
}

pub async fn find_group(call: &Call, raw: &str) -> Result<Result<GroupRow, Response>, Fallback> {
    let (raw, _) = strip_ext(raw);
    let pool = call.ctx.app.db.default_pool();
    let group = match crate::api::find::group_id(&call.ctx, raw).await? {
        Some(id) => gdb::find_active_group(pool, id).await?,
        None => None,
    };
    let Some(g) = group else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    Ok(Ok(g))
}

pub async fn load_context_obj(
    call: &Call,
    context_type: &str,
    context_id: i64,
) -> Result<Option<ContextObj>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match context_type {
        "Course" => Ok(gdb::find_course(pool, context_id).await?.map(ContextObj::Course)),
        "Account" => Ok(gdb::find_account(pool, context_id).await?.map(ContextObj::Account)),
        // `belongs_to :context, polymorphic:` validates the type, so another
        // is a corrupt row: `constantize` raises
        other => Err(Fallback::raised("NameError", format!("uninitialized constant {other}"))),
    }
}

pub async fn feature_enabled(
    call: &Call,
    target_ref: ContextRef,
    flag: &str,
) -> Result<bool, Fallback> {
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let env = FlagEnv {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let Some(target) = Target::load(&env, target_ref)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(false);
    };
    env.feature_enabled(&target, flag)
        .await
        .map_err(crate::api::raised::db_err)
}

/// Checks `Account#allow_assign_to_differentiation_tags?` (inherited setting, default false,
/// plus feature flag `:differentiation_tags` if applicable).
pub async fn account_allows_diff_tags(
    call: &Call,
    account_id: i64,
) -> Result<bool, Fallback> {
    let scope = GroupScope {
        accounts: vec![AccountId(account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let setting_on = perm
        .ask(|p| p.inherited_setting(AccountId(account_id), "allow_assign_to_differentiation_tags", false).0)
        .await?;
    Ok(setting_on)
}

/// Standard API prologue: English locale and `require_user`.
pub async fn api_prologue(call: &Call, lang: Option<&str>) -> Result<Option<Response>, Fallback> {
    english(call, lang).await?;
    require_user(call)
}

/// Batch-serialize a slice of `GroupRow`s using `canvas_serializers::group::group_json`.
pub async fn render_groups_json(
    call: &Call,
    groups: &[GroupRow],
    includes: &[String],
    include_inactive_users: bool,
    context_course: Option<i64>,
) -> Result<Vec<Map<String, Value>>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call);
    let need = GroupNeed {
        groups: groups.to_vec(),
        include_users: includes.iter().any(|s| s == "users"),
        include_inactive_users,
        include_group_category: includes.iter().any(|s| s == "group_category"),
        include_favorites: includes.iter().any(|s| s == "favorites"),
        viewer: me,
        context_course,
        ..Default::default()
    };
    let gr = GroupRows::load(pool, &need).await?;
    let s_need = gr.serializer_need(context_course);
    let rows = Rows::load(pool, &s_need, call.ctx.domain_root_account.id).await?;
    let mut scope = gr.policy_scope(me, call.ctx.domain_root_account.id);
    let r_scope = rows.policy_scope(me, call.ctx.domain_root_account.id);
    scope.users.extend(r_scope.users);
    scope.accounts.extend(r_scope.accounts);
    scope.courses.extend(r_scope.courses);

    let now = call.ctx.clock.now_naive();
    let mut perm = Perm::load(call, &scope).await?;
    let opts = GroupJsonOpts {
        includes,
        include_inactive_users,
        now,
        context_course,
    };
    let out = perm
        .ask(|p| {
            let v = view(call, p, &rows);
            groups
                .iter()
                .map(|g| group_json(&v, &gr, g.id, &opts))
                .collect::<Result<Vec<_>, Unported>>()
        })
        .await??;
    Ok(out)
}

/// Helper for routes that always hand off to Rails with a named reason.
pub async fn proxy_with_reason(app: AppState, req: Request, reason: &'static str) -> Response {
    let (parts, body) = req.into_parts();
    proxy::forward_parts(&app, parts, body, reason).await
}

/// MicrosoftSync::Group#syncer_job, shared by manual and enrollment syncs.
pub fn microsoft_sync_job(group_id: i64, strand_name: Option<String>) -> canvas_jobs::ruby::Target {
    use canvas_jobs::ruby::{self as ruby_jobs, RubyValue};
    let mut ivars = vec![
        (
            RubyValue::Str("job_state_record".into()),
            RubyValue::ActiveRecord {
                class: "MicrosoftSync::Group".into(),
                id: group_id,
            },
        ),
        (
            RubyValue::Str("steps_object".into()),
            RubyValue::Object {
                class: "MicrosoftSync::SyncerSteps".into(),
                ivars: vec![(
                    RubyValue::Str("group".into()),
                    RubyValue::ActiveRecord {
                        class: "MicrosoftSync::Group".into(),
                        id: group_id,
                    },
                )],
            },
        ),
    ];
    if let Some(strand_name) = strand_name {
        ivars.push((RubyValue::Str("strand".into()), RubyValue::Str(strand_name)));
    }
    ruby_jobs::Target::Object {
        class: "MicrosoftSync::StateMachineJob".into(),
        ivars,
    }
}
