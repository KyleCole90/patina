//! Route group `groups-collab` (`rust/docs/route-groups.md`):
//! `GroupsController`, `GroupCategoriesController`, `GroupMembershipsController`,
//! `CollaborationsController`, and `ConferencesController`.

mod bbb;
pub(crate) mod before;
mod categories;
pub(crate) mod collab_conf;
pub(crate) mod collab_conf_html;
mod collab_update;
mod collab_writes;
mod conf_extra;
mod conf_join;
pub(crate) mod conf_writes;
mod groups;
mod inflect;
mod memberships;
mod microsoft_sync;
pub(crate) mod pages;
mod web_extra;

use std::collections::HashMap;

use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use canvas_core::id::GlobalId;
use canvas_db::feature_flags::ContextRef;
use canvas_db::groups_collab_store::{
    self as gdb, AccountContextRow, CourseContextRow, GroupCategoryRow, GroupMembershipRow,
    GroupRow,
};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::group::{
    GroupJsonOpts, GroupNeed, GroupRows, group_category_json, group_json, group_membership_json,
};
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, Unported};
use serde_json::{Map, Value, json};

use super::courses::{Perm, english, require_user, ruby_array, view};
use super::ported;
use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Page};
use crate::proxy;

pub type Outcome = Result<Response, Fallback>;

pub fn routes() -> Router<AppState> {
    Router::new()
        // --- Groups API ---
        .route("/api/v1/courses/{course_id}/groups", ported(get(groups::course_context_index)))
        .route("/api/v1/courses/{course_id}/groups.json", ported(get(groups::course_context_index)))
        .route("/api/v1/accounts/{account_id}/groups", ported(get(groups::account_context_index)))
        .route("/api/v1/accounts/{account_id}/groups.json", ported(get(groups::account_context_index)))
        .route("/api/v1/users/self/groups", ported(get(groups::self_groups)))
        .route("/api/v1/users/self/groups.json", ported(get(groups::self_groups)))
        .route("/api/v1/groups", ported(post(groups::create_community)))
        .route("/api/v1/groups.json", ported(post(groups::create_community)))
        .route(
            "/api/v1/groups/{group_id}",
            ported(
                get(groups::show)
                    .put(groups::update)
                    .delete(groups::destroy)
                    .post(groups::method_override),
            ),
        )
        .route("/api/v1/groups/{group_id}/users", ported(get(groups::users).delete(memberships::destroy_bulk)))
        .route("/api/v1/groups/{group_id}/users.json", ported(get(groups::users).delete(memberships::destroy_bulk)))
        .route("/api/v1/groups/{group_id}/permissions", ported(get(groups::permissions)))
        .route("/api/v1/groups/{group_id}/permissions.json", ported(get(groups::permissions)))
        .route("/api/v1/groups/{group_id}/preview_html", ported(post(groups::preview_html)))
        .route("/api/v1/groups/{group_id}/preview_html.json", ported(post(groups::preview_html)))
        .route("/api/v1/groups/{group_id}/invite", ported(post(groups::invite)))
        .route("/api/v1/groups/{group_id}/invite.json", ported(post(groups::invite)))
        .route("/api/v1/groups/{group_id}/activity_stream", ported(get(groups::activity_stream)))
        .route("/api/v1/groups/{group_id}/activity_stream.json", ported(get(groups::activity_stream)))
        .route("/api/v1/groups/{group_id}/activity_stream/summary", ported(get(groups::activity_stream_summary)))
        .route("/api/v1/groups/{group_id}/activity_stream/summary.json", ported(get(groups::activity_stream_summary)))
        .route("/api/v1/courses/{course_id}/bulk_user_tags", ported(get(groups::bulk_user_tags)))
        .route("/api/v1/courses/{course_id}/bulk_user_tags.json", ported(get(groups::bulk_user_tags)))
        .route("/api/v1/group_categories/{group_category_id}/groups", ported(get(categories::groups).post(groups::create_in_category)))
        .route("/api/v1/group_categories/{group_category_id}/groups.json", ported(get(categories::groups).post(groups::create_in_category)))
        // --- Group Categories API ---
        .route(
            "/api/v1/courses/{course_id}/group_categories",
            ported(get(categories::course_index).post(categories::course_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/group_categories.json",
            ported(get(categories::course_index).post(categories::course_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/group_categories",
            ported(get(categories::account_index).post(categories::account_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/group_categories.json",
            ported(get(categories::account_index).post(categories::account_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/group_categories/bulk_manage_differentiation_tag",
            ported(post(categories::bulk_manage_differentiation_tag)),
        )
        .route(
            "/api/v1/courses/{course_id}/group_categories/bulk_manage_differentiation_tag.json",
            ported(post(categories::bulk_manage_differentiation_tag)),
        )
        .route(
            "/api/v1/courses/{course_id}/group_categories/export_tags",
            ported(get(categories::export_tags)),
        )
        .route(
            "/api/v1/courses/{course_id}/group_categories/export_tags.csv",
            ported(get(categories::export_tags)),
        )
        .route(
            "/api/v1/group_categories/{group_category_id}",
            ported(get(categories::show).put(categories::update).delete(categories::destroy)),
        )
        .route("/api/v1/group_categories/{group_category_id}/users", ported(get(categories::users)))
        .route("/api/v1/group_categories/{group_category_id}/users.json", ported(get(categories::users)))
        .route(
            "/api/v1/group_categories/{group_category_id}/assign_unassigned_members",
            ported(post(categories::assign_unassigned_members)),
        )
        .route(
            "/api/v1/group_categories/{group_category_id}/assign_unassigned_members.json",
            ported(post(categories::assign_unassigned_members)),
        )
        .route(
            "/api/v1/group_categories/{group_category_id}/export",
            ported(get(categories::export)),
        )
        .route(
            "/api/v1/group_categories/{group_category_id}/export.csv",
            ported(get(categories::export)),
        )
        .route(
            "/api/v1/group_categories/{group_category_id}/import",
            ported(post(categories::import)),
        )
        .route(
            "/api/v1/courses/{course_id}/group_categories/import_tags",
            ported(post(categories::import_tags)),
        )
        .route(
            "/group_categories",
            ported(get(categories::web_index).post(categories::web_root_create)),
        )
        .route(
            "/group_categories/{id}",
            ported(
                get(categories::web_show)
                    .put(categories::web_update)
                    .patch(categories::web_update)
                    .delete(categories::web_destroy),
            ),
        )
        .route(
            "/courses/{course_id}/group_categories",
            ported(post(categories::web_course_create)),
        )
        .route(
            "/courses/{course_id}/group_categories/{id}",
            ported(
                axum::routing::put(categories::web_ctx_update)
                    .patch(categories::web_ctx_update)
                    .delete(categories::web_ctx_destroy),
            ),
        )
        .route(
            "/accounts/{account_id}/group_categories",
            ported(post(categories::web_account_create)),
        )
        .route(
            "/accounts/{account_id}/group_categories/{id}",
            ported(
                axum::routing::put(categories::web_ctx_update)
                    .patch(categories::web_ctx_update)
                    .delete(categories::web_ctx_destroy),
            ),
        )
        .route("/group_categories/{id}/clone_with_name", ported(post(categories::clone_with_name)))
        // --- Group Memberships API ---
        .route(
            "/api/v1/groups/{group_id}/memberships",
            ported(get(memberships::index).post(memberships::create)),
        )
        .route(
            "/api/v1/groups/{group_id}/memberships.json",
            ported(get(memberships::index).post(memberships::create)),
        )
        .route(
            "/api/v1/groups/{group_id}/memberships/{membership_id}",
            ported(
                get(memberships::show_by_membership)
                    .put(memberships::update_by_membership)
                    .delete(memberships::destroy_by_membership)
                    .post(memberships::method_override_by_membership),
            ),
        )
        .route(
            "/api/v1/groups/{group_id}/users/{user_id}",
            ported(
                get(memberships::show_by_user)
                    .put(memberships::update_by_user)
                    .delete(memberships::destroy_by_user)
                    .post(memberships::method_override_by_user),
            ),
        )
        // --- Collaborations API ---
        .route(
            "/api/v1/courses/{course_id}/potential_collaborators",
            ported(get(collab_conf::course_potential_collaborators)),
        )
        .route(
            "/api/v1/courses/{course_id}/potential_collaborators.json",
            ported(get(collab_conf::course_potential_collaborators)),
        )
        .route(
            "/api/v1/groups/{group_id}/potential_collaborators",
            ported(get(collab_conf::group_potential_collaborators)),
        )
        .route(
            "/api/v1/groups/{group_id}/potential_collaborators.json",
            ported(get(collab_conf::group_potential_collaborators)),
        )
        .route(
            "/api/v1/courses/{course_id}/collaborations",
            ported(get(collab_conf::course_collaborations)),
        )
        .route(
            "/api/v1/courses/{course_id}/collaborations.json",
            ported(get(collab_conf::course_collaborations)),
        )
        .route(
            "/api/v1/groups/{group_id}/collaborations",
            ported(get(collab_conf::group_collaborations)),
        )
        .route(
            "/api/v1/groups/{group_id}/collaborations.json",
            ported(get(collab_conf::group_collaborations)),
        )
        .route(
            "/api/v1/courses/{course_id}/collaborations/{id}",
            ported(axum::routing::delete(collab_writes::course_destroy)),
        )
        .route(
            "/api/v1/groups/{group_id}/collaborations/{id}",
            ported(axum::routing::delete(collab_writes::group_destroy)),
        )
        .route(
            "/api/v1/collaborations/{id}/members",
            ported(get(collab_conf::collaboration_members)),
        )
        .route(
            "/api/v1/collaborations/{id}/members.json",
            ported(get(collab_conf::collaboration_members)),
        )
        // --- Conferences API ---
        .route("/api/v1/conferences", ported(get(collab_conf::conferences_for_user)))
        .route("/api/v1/conferences.json", ported(get(collab_conf::conferences_for_user)))
        .route(
            "/api/v1/courses/{course_id}/conferences",
            ported(get(collab_conf::course_conferences).post(conf_writes::course_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/conferences.json",
            ported(get(collab_conf::course_conferences).post(conf_writes::course_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/conferences",
            ported(get(collab_conf::group_conferences).post(conf_writes::group_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/conferences.json",
            ported(get(collab_conf::group_conferences).post(conf_writes::group_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/conferences/{conference_id}/recording_ready",
            ported(post(conf_extra::course_recording_ready)),
        )
        .route(
            "/api/v1/groups/{group_id}/conferences/{conference_id}/recording_ready",
            ported(post(conf_extra::group_recording_ready)),
        )
        // --- HTML / Web routes ---
        .route("/courses/{course_id}/groups", ported(get(pages::course_groups_html).post(groups::web_course_create)))
        .route("/accounts/{account_id}/groups", ported(get(pages::account_groups_html).post(groups::web_account_create)))
        // Rails routes a trailing slash the same (groups_admin_spec sends one)
        .route("/accounts/{account_id}/groups/", ported(get(pages::account_groups_html)))
        .route("/groups", ported(get(pages::groups_index_html).post(groups::web_root_create)))
        .route("/groups/new", ported(get(web_extra::root_new_html)))
        .route("/courses/{course_id}/groups/new", ported(get(web_extra::course_new_html)))
        .route("/accounts/{account_id}/groups/new", ported(get(web_extra::account_new_html)))
        .route("/groups/{group_id}/members", ported(get(web_extra::context_group_members)))
        .route(
            "/courses/{course_id}/group_unassigned_members",
            ported(get(web_extra::course_unassigned_members)),
        )
        .route(
            "/accounts/{account_id}/group_unassigned_members",
            ported(get(web_extra::account_unassigned_members)),
        )
        .route(
            "/groups/{group_id}/accept_invitation/{uuid}",
            ported(get(web_extra::accept_invitation)),
        )
        .route(
            "/groups/{id}",
            ported(
                get(pages::group_show_html)
                    .put(groups::web_update)
                    .patch(groups::web_update)
                    .delete(groups::web_destroy),
            ),
        )
        .route(
            "/courses/{course_id}/groups/{id}",
            ported(
                get(pages::context_group_show_html)
                    .put(groups::web_course_update)
                    .patch(groups::web_course_update)
                    .delete(groups::web_course_destroy),
            ),
        )
        .route(
            "/accounts/{account_id}/groups/{id}",
            ported(
                get(pages::context_group_show_html)
                    .put(groups::web_account_update)
                    .patch(groups::web_account_update)
                    .delete(groups::web_account_destroy),
            ),
        )
        .route("/groups/{group_id}/add_user", ported(post(groups::web_add_user)))
        .route("/groups/{group_id}/remove_user/{user_id}", ported(axum::routing::delete(groups::web_remove_user)))
        .route(
            "/courses/{course_id}/collaborations",
            ported(get(collab_conf_html::course_collaborations_html).post(collab_writes::create)),
        )
        .route(
            "/courses/{course_id}/collaborations/",
            ported(get(collab_conf_html::course_collaborations_html).post(collab_writes::create)),
        )
        .route(
            "/courses/{course_id}/collaborations/{id}",
            ported(
                get(collab_writes::course_show)
                    .put(collab_writes::course_update)
                    .patch(collab_writes::course_update)
                    .delete(collab_writes::course_destroy)
                    .post(collab_writes::course_method_override),
            ),
        )
        .route(
            "/courses/{course_id}/lti_collaborations",
            ported(get(collab_conf_html::course_lti_collaborations_html)),
        )
        .route(
            "/courses/{course_id}/lti_collaborations/{*all}",
            ported(get(collab_conf_html::course_lti_collaborations_wildcard)),
        )
        .route(
            "/groups/{group_id}/collaborations",
            ported(get(collab_conf_html::group_collaborations_html).post(collab_writes::create)),
        )
        .route(
            "/groups/{group_id}/collaborations/",
            ported(get(collab_conf_html::group_collaborations_html).post(collab_writes::create)),
        )
        .route(
            "/groups/{group_id}/collaborations/{id}",
            ported(
                get(pages::collaborations_html)
                    .put(collab_writes::group_update)
                    .patch(collab_writes::group_update)
                    .delete(collab_writes::group_destroy)
                    .post(collab_writes::group_method_override),
            ),
        )
        .route(
            "/groups/{group_id}/lti_collaborations",
            ported(get(collab_conf_html::group_lti_collaborations_html)),
        )
        .route(
            "/groups/{group_id}/lti_collaborations/{*all}",
            ported(get(collab_conf_html::group_lti_collaborations_wildcard)),
        )
        .route(
            "/courses/{course_id}/conferences",
            ported(get(collab_conf_html::course_conferences_html).post(conf_writes::course_create)),
        )
        .route(
            "/courses/{course_id}/conferences/{id}",
            ported(
                get(collab_conf_html::course_conference_show)
                    .put(conf_extra::course_update)
                    .patch(conf_extra::course_update)
                    .delete(conf_extra::course_destroy),
            ),
        )
        .route(
            "/courses/{course_id}/conferences/{conference_id}/join",
            ported(get(conf_join::course_join).post(conf_join::course_join)),
        )
        .route(
            "/courses/{course_id}/conferences/{conference_id}/close",
            ported(get(conf_extra::course_close).post(conf_extra::course_close)),
        )
        .route(
            "/courses/{course_id}/conferences/{conference_id}/settings",
            ported(get(conf_extra::course_settings)),
        )
        .route(
            "/courses/{course_id}/conferences/{conference_id}/recording",
            ported(get(conf_extra::course_recording).delete(conf_extra::course_delete_recording)),
        )
        .route(
            "/groups/{group_id}/conferences",
            ported(get(collab_conf_html::group_conferences_html).post(conf_writes::group_create)),
        )
        .route(
            "/groups/{group_id}/conferences/{id}",
            ported(
                get(collab_conf_html::group_conference_show)
                    .put(conf_extra::group_update)
                    .patch(conf_extra::group_update)
                    .delete(conf_extra::group_destroy),
            ),
        )
        .route(
            "/groups/{group_id}/conferences/{conference_id}/join",
            ported(get(conf_join::group_join).post(conf_join::group_join)),
        )
        .route(
            "/groups/{group_id}/conferences/{conference_id}/close",
            ported(get(conf_extra::group_close).post(conf_extra::group_close)),
        )
        .route(
            "/groups/{group_id}/conferences/{conference_id}/settings",
            ported(get(conf_extra::group_settings)),
        )
        .route(
            "/groups/{group_id}/conferences/{conference_id}/recording",
            ported(get(conf_extra::group_recording).delete(conf_extra::group_delete_recording)),
        )
        .merge(microsoft_sync::routes())
}

pub(crate) const GRANULAR_MANAGE_GROUPS: &[&str] = &[
    "manage_groups_add",
    "manage_groups_manage",
    "manage_groups_delete",
];

pub(crate) const GRANULAR_MANAGE_TAGS: &[&str] = &[
    "manage_tags_add",
    "manage_tags_manage",
    "manage_tags_delete",
];

pub(crate) const GRANULAR_MANAGE_COURSE_CONTENT: &[&str] = &[
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

#[derive(Clone, Copy)]
pub(crate) enum ActionCat {
    Add,
    Manage,
    Delete,
    View,
}

impl ActionCat {
    pub fn rights(self, non_collaborative: bool) -> &'static [&'static str] {
        match (self, non_collaborative) {
            (ActionCat::Add, false) => &["manage_groups_add"],
            (ActionCat::Add, true) => &["manage_tags_add"],
            (ActionCat::Manage, false) => &["manage_groups_manage"],
            (ActionCat::Manage, true) => &["manage_tags_manage"],
            (ActionCat::Delete, false) => &["manage_groups_delete"],
            (ActionCat::Delete, true) => &["manage_tags_delete"],
            (ActionCat::View, false) => GRANULAR_MANAGE_GROUPS,
            (ActionCat::View, true) => GRANULAR_MANAGE_TAGS,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum ContextObj {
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
pub(crate) fn strip_ext(raw: &str) -> (&str, Option<&str>) {
    if let Some(stem) = raw.strip_suffix(".json") {
        (stem, Some("json"))
    } else if let Some(stem) = raw.strip_suffix(".csv") {
        (stem, Some("csv"))
    } else {
        (raw, None)
    }
}

pub(crate) fn local_id(raw: &str) -> Result<i64, Fallback> {
    let Some(gid) = GlobalId::parse(raw).map(|g| g.0).or_else(|| crate::api::find::no_row(raw)) else {
        return Err(Fallback("non-numeric id"));
    };
    Ok(gid)
}

pub(crate) fn generate_uuid() -> String {
    let mut bytes = [0u8; 20];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    let _ = getrandom::fill(&mut bytes);
    u64::from_le_bytes(bytes)
}

pub(crate) fn viewer_id(call: &Call) -> Option<i64> {
    call.ctx.login.as_ref().map(|l| l.user.id)
}

pub(crate) fn is_token_request(call: &Call) -> bool {
    call.ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, crate::Source::Token(_)))
}

/// `infer_locale(context:)` for a course or account context: English only.
pub(crate) async fn check_context_english(call: &Call, ctx: &ContextObj) -> Result<(), Fallback> {
    use crate::api::locale::Context;
    let context = match ctx {
        ContextObj::Course(c) => Context::Course(c.locale.as_deref(), c.account_id),
        ContextObj::Account(a) => Context::Account(a.id),
    };
    crate::api::locale::english(&call.ctx, context).await
}

pub(crate) async fn find_course(call: &Call, raw: &str) -> Result<Result<CourseContextRow, Response>, Fallback> {
    let (raw, _) = strip_ext(raw);
    let pool = call.ctx.app.db.default_pool();
    let course = if let Some(sis) = raw.strip_prefix("sis_course_id:") {
        gdb::find_course_by_sis(pool, call.ctx.domain_root_account.id, sis).await?
    } else {
        let id = local_id(raw)?;
        gdb::find_course(pool, id).await?
    };
    let Some(c) = course else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if c.workflow_state == "deleted" {
        crate::api::find::deleted_course(&call.ctx)?;
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    Ok(Ok(c))
}

pub(crate) async fn find_account(call: &Call, raw: &str) -> Result<Result<AccountContextRow, Response>, Fallback> {
    let (raw, _) = strip_ext(raw);
    let pool = call.ctx.app.db.default_pool();
    let acc = match raw {
        "self" => gdb::find_account(pool, call.ctx.domain_root_account.id).await?,
        "site_admin" => {
            let sa = crate::site_admin::id(&call.ctx).await?;
            gdb::find_account(pool, sa).await?
        }
        "default" => {
            let d = crate::site_admin::default_id(&call.ctx).await?;
            gdb::find_account(pool, d).await?
        }
        other => {
            if let Some(sis) = other.strip_prefix("sis_account_id:") {
                gdb::find_account_by_sis(pool, call.ctx.domain_root_account.id, sis).await?
            } else {
                let id = local_id(other)?;
                gdb::find_account(pool, id).await?
            }
        }
    };
    let Some(a) = acc.filter(|a| a.workflow_state != "deleted") else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    Ok(Ok(a))
}

pub(crate) async fn find_group(call: &Call, raw: &str) -> Result<Result<GroupRow, Response>, Fallback> {
    let (raw, _) = strip_ext(raw);
    let pool = call.ctx.app.db.default_pool();
    let group = if let Some(sis) = raw.strip_prefix("sis_group_id:") {
        gdb::find_active_group_by_sis(pool, call.ctx.domain_root_account.id, sis).await?
    } else {
        let id = local_id(raw)?;
        gdb::find_active_group(pool, id).await?
    };
    let Some(g) = group else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    Ok(Ok(g))
}

pub(crate) async fn find_group_category(
    call: &Call,
    raw: &str,
) -> Result<Result<GroupCategoryRow, Response>, Fallback> {
    let (raw, _) = strip_ext(raw);
    let pool = call.ctx.app.db.default_pool();
    let cat = if let Some(sis) = raw.strip_prefix("sis_group_category_id:") {
        gdb::find_active_group_category_by_sis(pool, call.ctx.domain_root_account.id, sis).await?
    } else {
        let id = local_id(raw)?;
        gdb::find_active_group_category(pool, id).await?
    };
    let Some(c) = cat else {
        return Ok(Err(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({"status": "not found"}),
        ))));
    };
    Ok(Ok(c))
}

pub(crate) async fn load_context_obj(
    call: &Call,
    context_type: &str,
    context_id: i64,
) -> Result<Option<ContextObj>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match context_type {
        "Course" => Ok(gdb::find_course(pool, context_id).await?.map(ContextObj::Course)),
        "Account" => Ok(gdb::find_account(pool, context_id).await?.map(ContextObj::Account)),
        _ => Err(Fallback("unsupported group context_type")),
    }
}

/// `@group_category.context`. A category whose context is unset or gone has
/// none, and `check_group_authorization` then calls `grants_any_right?` on
/// nil: Rails answers its 500 with an `ErrorReport`. Outside `/api/` that is
/// Rails' HTML 500 page, which Rust doesn't render.
pub(crate) async fn category_context(call: &Call, cat: &GroupCategoryRow) -> Result<ContextObj, Fallback> {
    let ctx = match (cat.context_type.as_deref(), cat.context_id) {
        (Some(ct), Some(cid)) => load_context_obj(call, ct, cid).await?,
        _ => None,
    };
    match ctx {
        Some(ctx) => Ok(ctx),
        None if !call.ctx.api => Err(Fallback("group category without context (HTML 500 page)")),
        None => Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method 'grants_any_right?' for nil".into(),
        })),
    }
}

pub(crate) async fn feature_enabled(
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
pub(crate) async fn account_allows_diff_tags(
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

/// Checks if a built-in course tab is enabled (`tab_enabled?(Course::TAB_PEOPLE, no_render: true)` etc.).
/// For simple standard tab checks without custom LTI/plugin overrides; falls back if `tab_configuration` is complex.
pub(crate) fn course_tab_hidden(course: &CourseContextRow, tab_id: &str) -> Result<bool, Fallback> {
    let Some(raw) = course.tab_configuration.as_deref() else {
        return Ok(false);
    };
    if raw.trim().is_empty() {
        return Ok(false);
    }
    let docs = yaml_rust2::YamlLoader::load_from_str(raw)
        .map_err(|_| Fallback("course tab_configuration YAML"))?;
    let Some(yaml_rust2::Yaml::Array(items)) = docs.first() else {
        return Ok(false);
    };
    for item in items {
        if let yaml_rust2::Yaml::Hash(map) = item {
            let id = map
                .get(&yaml_rust2::Yaml::String("id".into()))
                .and_then(|v| v.as_str());
            if id == Some(tab_id) {
                let hidden = map
                    .get(&yaml_rust2::Yaml::String("hidden".into()))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                return Ok(hidden);
            }
        }
    }
    Ok(false)
}

/// Standard API prologue: English locale and `require_user`.
pub(crate) async fn api_prologue(call: &Call, lang: Option<&str>) -> Result<Option<Response>, Fallback> {
    english(call, lang).await?;
    require_user(call)
}

/// Paginate a slice with `Page::from_params` and return `(slice, link_header)`.
pub(crate) fn paginate_slice<'a, T>(
    call: &Call,
    path: &str,
    items: &'a [T],
) -> Result<(&'a [T], String), Fallback> {
    let page = Page::from_params(&call.params, items.len()).ok_or(Fallback::INVALID_PAGE)?;
    let base = format!("{}{path}", call.origin);
    Ok((page.slice(items), page.link_header(&base, &call.params)))
}

/// Batch-serialize a slice of `GroupRow`s using `canvas_serializers::group::group_json`.
pub(crate) async fn render_groups_json(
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

/// Batch-serialize a slice of `GroupCategoryRow`s using `canvas_serializers::group::group_category_json`.
pub(crate) async fn render_categories_json(
    call: &Call,
    categories: &[GroupCategoryRow],
    includes: &[String],
) -> Result<Vec<Map<String, Value>>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call);
    let has = |n: &str| includes.iter().any(|s| s == n);
    let need = GroupNeed {
        categories: categories.to_vec(),
        include_progress_url: has("progress_url"),
        include_groups_count: has("groups_count"),
        include_unassigned_users_count: has("unassigned_users_count"),
        include_category_groups: has("groups"),
        viewer: me,
        ..Default::default()
    };
    let gr = GroupRows::load(pool, &need).await?;
    let s_need = gr.serializer_need(None);
    let rows = Rows::load(pool, &s_need, call.ctx.domain_root_account.id).await?;
    let mut scope = gr.policy_scope(me, call.ctx.domain_root_account.id);
    let r_scope = rows.policy_scope(me, call.ctx.domain_root_account.id);
    scope.users.extend(r_scope.users);
    scope.accounts.extend(r_scope.accounts);
    scope.courses.extend(r_scope.courses);

    let now = call.ctx.clock.now_naive();
    let mut perm = Perm::load(call, &scope).await?;
    let out = perm
        .ask(|p| {
            let v = view(call, p, &rows);
            categories
                .iter()
                .map(|c| group_category_json(&v, &gr, c.id, includes, now))
                .collect::<Result<Vec<_>, Unported>>()
        })
        .await??;
    Ok(out)
}

/// Batch-serialize `GroupMembershipRow`s using `canvas_serializers::group::group_membership_json`.
pub(crate) async fn render_memberships_json(
    call: &Call,
    group: &GroupRow,
    memberships: &[GroupMembershipRow],
    includes: &[String],
    just_created: bool,
) -> Result<Vec<Map<String, Value>>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call);
    let rows = Rows::load(pool, &Need::default(), call.ctx.domain_root_account.id).await?;
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        accounts: vec![AccountId(group.root_account_id), AccountId(call.ctx.domain_root_account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let out = perm
        .ask(|p| {
            let v = view(call, p, &rows);
            memberships
                .iter()
                .map(|m| group_membership_json(&v, group, m, includes, just_created))
                .collect::<Result<Vec<_>, Unported>>()
        })
        .await??;
    Ok(out)
}

/// Serializes users via `canvas_serializers::user::user_json` while also supporting
/// `include[]=sections` (which `user_json` itself marks unported) in exact Rails key order.
pub(crate) async fn render_users_with_extras(
    call: &Call,
    user_ids: &[i64],
    context_course: Option<i64>,
    includes: &[String],
    excludes: &[String],
    group_submissions: Option<&HashMap<i64, Vec<i64>>>,
    inactive_students: Option<&std::collections::HashSet<i64>>,
) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call);
    let want_sections = includes.iter().any(|i| i == "sections");
    let mut base_includes: Vec<String> = includes
        .iter()
        .filter(|i| !matches!(i.as_str(), "sections" | "group_submissions" | "active_status"))
        .cloned()
        .collect();
    // If any include is `uuid` or `lti_id`, `user_json` will return Unported and we'll fall back cleanly.
    let _ = &mut base_includes;

    let sections_by_user: HashMap<i64, String> = if want_sections {
        let pairs = gdb::user_section_names(pool, user_ids).await?;
        let mut by_u: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
        for (uid, sid, name) in pairs {
            let entry = by_u.entry(uid).or_default();
            if !entry.iter().any(|(id, _)| *id == sid) {
                entry.push((sid, name));
            }
        }
        by_u.into_iter()
            .map(|(uid, list)| {
                let joined = list.into_iter().map(|(_, n)| n).collect::<Vec<_>>().join(", ");
                (uid, joined)
            })
            .collect()
    } else {
        HashMap::new()
    };

    let need = Need {
        course: context_course,
        users: user_ids.to_vec(),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut perm = Perm::load(call, &rows.policy_scope(me, call.ctx.domain_root_account.id)).await?;
    let body = perm
        .ask(|p| {
            let v = view(call, p, &rows);
            user_ids
                .iter()
                .map(|&uid| {
                    let mut map = v.user_json(&UserArgs {
                        user: uid,
                        includes: &base_includes,
                        course: context_course,
                        enrollments: None,
                        excludes,
                    })?;
                    if want_sections {
                        let sec_str = sections_by_user.get(&uid).cloned().unwrap_or_default();
                        insert_sections_in_order(&mut map, Value::String(sec_str));
                    }
                    if let Some(subs) = group_submissions {
                        let val = match subs.get(&uid) {
                            Some(ids) => Value::Array(ids.iter().map(|&id| json!(id)).collect()),
                            None => Value::Null,
                        };
                        map.insert("group_submissions".into(), val);
                    }
                    if let Some(inact) = inactive_students {
                        map.insert("is_inactive".into(), Value::Bool(inact.contains(&uid)));
                    }
                    Ok(Value::Object(map))
                })
                .collect::<Result<Vec<_>, Unported>>()
        })
        .await??;
    Ok(body)
}

/// Inserts `"sections"` right before any keys that follow it in `lib/api/v1/user.rb`
/// (`group_ids`, `locale`, `terms_of_use`, `custom_links`).
fn insert_sections_in_order(map: &mut Map<String, Value>, val: Value) {
    const AFTER: &[&str] = &["group_ids", "locale", "terms_of_use", "custom_links"];
    if !AFTER.iter().any(|k| map.contains_key(*k)) {
        map.insert("sections".into(), val);
        return;
    }
    let old = std::mem::take(map);
    let mut inserted = false;
    for (k, v) in old {
        if !inserted && AFTER.contains(&k.as_str()) {
            map.insert("sections".into(), val.clone());
            inserted = true;
        }
        map.insert(k, v);
    }
    if !inserted {
        map.insert("sections".into(), val);
    }
}

/// Helper for routes that always hand off to Rails with a named reason.
pub(crate) async fn proxy_with_reason(app: AppState, req: Request, reason: &'static str) -> Response {
    let (parts, body) = req.into_parts();
    proxy::forward_parts(&app, parts, body, reason).await
}

/// `render json: @record.errors, status: :bad_request` for one attribute's one error.
pub(crate) fn validation_error(call: &Call, attr: &str, message: &str, kind: &str) -> Response {
    call.error(ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!({ "errors": { attr: [{ "attribute": attr, "message": message, "type": kind }] } }),
    ))
}

/// `render json: @record.errors, status: :bad_request` for errors added
/// with string messages, in the order the model's validations added them.
pub(crate) fn validation_errors(call: &Call, errors: &[(&str, String)]) -> Response {
    let entries: Vec<_> = errors.iter().map(|(a, m)| (*a, m.as_str(), m.as_str())).collect();
    call.error(ApiError::Json(StatusCode::BAD_REQUEST, crate::api::error::record_errors(&entries)))
}

pub(crate) fn params_array(call: &Call, name: &str) -> Vec<String> {
    ruby_array(&call.params, name).unwrap_or_default()
}
