//! `Api::V1::Group#group_json`, `#group_membership_json`, and
//! `Api::V1::GroupCategory#group_category_json`
//! (`lib/api/v1/group.rb`, `lib/api/v1/group_category.rb`).

use std::collections::{BTreeSet, HashMap, HashSet};

use canvas_db::groups_collab_store::{
    self as gdb, AccountContextRow, AvatarAttachmentRow, CourseContextRow, DECIMAL_MEGABYTE,
    DEFAULT_GROUP_STORAGE_QUOTA, GroupCategoryRow, GroupMembershipRow, GroupRow, ProgressRow,
};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::CourseState;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::user::UserArgs;
use crate::{Json, Need, ProjectionError, View, opt, time};

fn uniq(ids: impl IntoIterator<Item = i64>) -> Vec<i64> {
    ids.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

fn has(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

/// What group/category serializer calls need loaded.
#[derive(Clone, Debug, Default)]
pub struct GroupNeed {
    pub groups: Vec<GroupRow>,
    pub categories: Vec<GroupCategoryRow>,
    pub include_users: bool,
    pub include_inactive_users: bool,
    pub include_group_category: bool,
    pub include_favorites: bool,
    pub include_progress_url: bool,
    pub include_groups_count: bool,
    pub include_unassigned_users_count: bool,
    pub include_category_groups: bool,
    pub viewer: Option<i64>,
    /// Context course for `user_json` inside `group_json(include: ["users"])`,
    /// when the controller `@context` is a Course.
    pub context_course: Option<i64>,
}

/// Preloaded data for `group_json`, `group_category_json`, and `group_membership_json`.
#[derive(Default)]
pub struct GroupRows {
    pub groups: HashMap<i64, GroupRow>,
    pub categories: HashMap<i64, GroupCategoryRow>,
    pub courses: HashMap<i64, CourseContextRow>,
    pub accounts: HashMap<i64, AccountContextRow>,
    pub account_group_quotas: HashMap<i64, i64>,
    pub default_group_quota: i64,
    pub avatars: HashMap<i64, AvatarAttachmentRow>,
    pub members_counts: HashMap<i64, i64>,
    pub has_submission: HashSet<i64>,
    pub favorites: HashSet<i64>,
    pub category_groups_count: HashMap<i64, i64>,
    pub category_unassigned_count: HashMap<i64, i64>,
    pub category_is_member: HashSet<i64>,
    pub category_progress: HashMap<i64, ProgressRow>,
    pub category_groups: HashMap<i64, Vec<i64>>,
    /// Per group: member user IDs in `order_by_sortable_name` (loaded when `include_users` is true).
    /// Stored separately for admin vs non-admin viewers so pure serialization can pick based on Policy.
    pub group_users_admin: HashMap<i64, Vec<i64>>,
    pub group_users_non_admin: HashMap<i64, Vec<i64>>,
    pub group_active_users: HashMap<i64, HashSet<i64>>,
    /// Course ID -> visible student IDs if `viewer` has `limit_privileges_to_course_section`.
    pub section_restricted_courses: HashMap<i64, Vec<i64>>,
    pub restricted_member_counts: HashMap<i64, i64>,
}

impl GroupRows {
    pub async fn load(pool: &canvas_db::PgPool, need: &GroupNeed) -> Result<GroupRows, canvas_db::Error> {
        let mut gr = GroupRows::default();
        let default_quota = gdb::setting_get(pool, "group_default_quota")
            .await?
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(DEFAULT_GROUP_STORAGE_QUOTA);
        gr.default_group_quota = default_quota;

        for c in &need.categories {
            gr.categories.insert(c.id, c.clone());
        }
        for g in &need.groups {
            gr.groups.insert(g.id, g.clone());
        }

        // If categories need their groups (`includes[]=groups`), load them now.
        if need.include_category_groups && !gr.categories.is_empty() {
            let cat_ids: Vec<i64> = gr.categories.keys().copied().collect();
            let cat_groups = gdb::list_categories_groups(pool, &cat_ids).await?;
            for g in cat_groups {
                if let Some(cid) = g.group_category_id {
                    gr.category_groups.entry(cid).or_default().push(g.id);
                }
                gr.groups.insert(g.id, g);
            }
        }

        // Load any categories referenced by loaded groups that weren't already passed in.
        let missing_cats = uniq(
            gr.groups
                .values()
                .filter_map(|g| g.group_category_id)
                .filter(|id| !gr.categories.contains_key(id)),
        );
        for c in gdb::group_categories_by_ids(pool, &missing_cats).await? {
            gr.categories.insert(c.id, c);
        }

        let group_ids: Vec<i64> = gr.groups.keys().copied().collect();
        let cat_ids: Vec<i64> = gr.categories.keys().copied().collect();

        // Context courses & accounts
        let course_ids = uniq(
            gr.groups
                .values()
                .filter(|g| g.context_type == "Course")
                .map(|g| g.context_id)
                .chain(
                    gr.categories
                        .values()
                        .filter(|c| c.context_type.as_deref() == Some("Course"))
                        .filter_map(|c| c.context_id),
                )
                .chain(need.context_course),
        );
        for c in gdb::courses_by_ids(pool, &course_ids).await? {
            gr.courses.insert(c.id, c);
        }

        let account_ids = uniq(
            gr.groups
                .values()
                .flat_map(|g| {
                    let mut v = vec![g.account_id, g.root_account_id];
                    if g.context_type == "Account" {
                        v.push(g.context_id);
                    }
                    v
                })
                .chain(gr.categories.values().flat_map(|c| {
                    let mut v = vec![c.root_account_id];
                    if c.context_type.as_deref() == Some("Account") {
                        if let Some(id) = c.context_id {
                            v.push(id);
                        }
                    }
                    v
                })),
        );
        for a in gdb::accounts_by_ids(pool, &account_ids).await? {
            gr.accounts.insert(a.id, a);
        }

        // Resolve default_group_storage_quota for each group's account
        let quota_accounts = uniq(gr.groups.values().map(|g| g.account_id));
        for aid in quota_accounts {
            if let Some(q) = gdb::account_default_group_storage_quota(pool, aid).await? {
                gr.account_group_quotas.insert(aid, q);
            }
        }

        // Group metadata
        if !group_ids.is_empty() {
            let avatar_ids = uniq(gr.groups.values().filter_map(|g| g.avatar_attachment_id));
            for att in gdb::avatar_attachments_by_ids(pool, &avatar_ids).await? {
                gr.avatars.insert(att.id, att);
            }
            for (gid, cnt) in gdb::group_members_counts(pool, &group_ids).await? {
                gr.members_counts.insert(gid, cnt);
            }
            for gid in gdb::groups_with_submissions(pool, &group_ids).await? {
                gr.has_submission.insert(gid);
            }
            if need.include_favorites {
                if let Some(uid) = need.viewer {
                    for gid in gdb::favorite_group_ids(pool, uid, &group_ids).await? {
                        gr.favorites.insert(gid);
                    }
                }
            }
            // Section restrictions for viewer in any course context
            if let Some(uid) = need.viewer {
                for &cid in &course_ids {
                    if gdb::user_has_section_restrictions(pool, cid, uid).await? {
                        let vis = gdb::get_visible_student_ids_in_course(pool, cid, uid).await?;
                        gr.section_restricted_courses.insert(cid, vis);
                    }
                }
                for g in gr.groups.values() {
                    if g.context_type == "Course" {
                        if let Some(vis) = gr.section_restricted_courses.get(&g.context_id) {
                            let cnt = gdb::count_visible_group_members(pool, g.id, vis).await?;
                            gr.restricted_member_counts.insert(g.id, cnt);
                        }
                    }
                }
            }

            if need.include_users {
                for g in gr.groups.values() {
                    let cid = (g.context_type == "Course").then_some(g.context_id);
                    let vis = cid.and_then(|c| gr.section_restricted_courses.get(&c).map(Vec::as_slice));
                    let admin_u = gdb::group_member_user_ids_for_json(
                        pool,
                        g.id,
                        cid,
                        true,
                        need.include_inactive_users,
                        vis,
                    )
                    .await?;
                    let non_admin_u = gdb::group_member_user_ids_for_json(
                        pool,
                        g.id,
                        cid,
                        false,
                        need.include_inactive_users,
                        vis,
                    )
                    .await?;
                    gr.group_users_admin.insert(g.id, admin_u);
                    gr.group_users_non_admin.insert(g.id, non_admin_u);
                    if need.include_inactive_users {
                        let active = gdb::group_participating_user_ids_in_context(pool, g.id, cid).await?;
                        gr.group_active_users.insert(g.id, active.into_iter().collect());
                    }
                }
            }
        }

        // Category metadata
        if !cat_ids.is_empty() {
            if let Some(uid) = need.viewer {
                for cid in gdb::category_member_ids_for_user(pool, uid, &cat_ids).await? {
                    gr.category_is_member.insert(cid);
                }
            }
            if need.include_groups_count {
                for (cid, cnt) in gdb::category_active_groups_counts(pool, &cat_ids).await? {
                    gr.category_groups_count.insert(cid, cnt);
                }
            }
            if need.include_progress_url {
                for p in gdb::category_pending_progresses(pool, &cat_ids).await? {
                    gr.category_progress.insert(p.context_id, p);
                }
            }
            if need.include_unassigned_users_count {
                for cat in gr.categories.values() {
                    if let (Some(ct), Some(cid)) = (cat.context_type.as_deref(), cat.context_id) {
                        let allows_multi = matches!(
                            cat.role.as_deref(),
                            Some("student_organized" | "communities")
                        );
                        let cnt = gdb::category_unassigned_users_count(
                            pool,
                            ct,
                            cid,
                            cat.id,
                            allows_multi,
                        )
                        .await?;
                        gr.category_unassigned_count.insert(cat.id, cnt);
                    }
                }
            }
        }

        Ok(gr)
    }

    /// Users that `Rows::load` must load so `user_display_json` (leader) and `user_json` (members) work.
    pub fn serializer_need(&self, context_course: Option<i64>) -> Need {
        let users = uniq(
            self.groups
                .values()
                .filter_map(|g| g.leader_id)
                .chain(self.group_users_admin.values().flatten().copied())
                .chain(self.group_users_non_admin.values().flatten().copied()),
        );
        Need {
            course: context_course,
            account_json: self.groups.values().filter(|g| g.context_type == "Account").map(|g| g.account_id).collect(),
            users,
            ..Need::default()
        }
    }

    /// Policy scope needed to evaluate Group, Course, and Account permissions for all loaded rows.
    pub fn policy_scope(&self, viewer: Option<i64>, domain_root: i64) -> GroupScope {
        let mut users: BTreeSet<i64> = self.groups.values().filter_map(|g| g.leader_id).collect();
        users.extend(self.group_users_admin.values().flatten().copied());
        users.extend(self.group_users_non_admin.values().flatten().copied());
        if let Some(v) = viewer {
            users.insert(v);
        }
        let accounts = uniq(
            self.accounts
                .keys()
                .copied()
                .chain([domain_root]),
        );
        let courses = uniq(self.courses.keys().copied());
        let groups = uniq(self.groups.keys().copied());
        GroupScope {
            users: users.into_iter().map(UserId).collect(),
            accounts: accounts.into_iter().map(AccountId).collect(),
            courses: courses.into_iter().map(CourseId).collect(),
            groups,
            ..GroupScope::default()
        }
    }
}

/// Options for [`group_json`].
pub struct GroupJsonOpts<'a> {
    pub includes: &'a [String],
    pub include_inactive_users: bool,
    pub now: NaiveDateTime,
    /// The controller's `@context` course, if any (passed to `user_json` when `include[]=users`).
    pub context_course: Option<i64>,
}

/// `Api::V1::Group#group_json(group, user, session, options)`.
pub fn group_json(view: &View<'_>, gr: &GroupRows, group_id: i64, opts: &GroupJsonOpts<'_>) -> Json {
    let g = gr
        .groups
        .get(&group_id)
        .unwrap_or_else(|| panic!("group {group_id} not loaded"));

    if has(opts.includes, "tabs") {
        return Err(ProjectionError::Missing("group_json tabs"));
    }

    let me = view.viewer.map(UserId);
    let policy_group = view.p.facts.group_facts.groups.get(&g.id);

    let mut hash = Map::new();
    // API_GROUP_JSON_OPTS[:only]: id name description is_public join_level group_category_id max_membership created_at
    hash.insert("id".into(), g.id.into());
    hash.insert("name".into(), opt(g.name.clone()));
    hash.insert("description".into(), opt(g.description.clone()));
    hash.insert("is_public".into(), opt(g.is_public));
    hash.insert("join_level".into(), opt(g.join_level.clone()));
    hash.insert("group_category_id".into(), opt(g.group_category_id));
    hash.insert("max_membership".into(), opt(g.max_membership));
    hash.insert("created_at".into(), time(Some(g.created_at)));

    // API_GROUP_JSON_OPTS[:methods]: members_count storage_quota_mb
    let members_count = if let Some(&restricted) = gr.restricted_member_counts.get(&g.id) {
        restricted
    } else {
        gr.members_counts.get(&g.id).copied().unwrap_or(0)
    };
    let quota = g
        .storage_quota
        .or_else(|| gr.account_group_quotas.get(&g.account_id).copied())
        .unwrap_or(gr.default_group_quota);
    hash.insert("members_count".into(), members_count.into());
    hash.insert("storage_quota_mb".into(), (quota / DECIMAL_MEGABYTE).into());

    // `permissions` (added by api_json when include[]=permissions)
    if has(opts.includes, "permissions") {
        let Some(pg) = policy_group else {
            return Err(ProjectionError::Missing("group_json permissions without policy group"));
        };
        let can = |r: &str| view.p.grants(pg, me, r);
        let create_discussion_topic = can("create_forum") || can("moderate_forum");
        let join = can("join");
        let create_announcement =
            can("create_forum") || (can("read_announcements") && can("moderate_forum"));
        let mut perms = Map::new();
        perms.insert("create_discussion_topic".into(), create_discussion_topic.into());
        perms.insert("join".into(), join.into());
        perms.insert("create_announcement".into(), create_announcement.into());
        hash.insert("permissions".into(), Value::Object(perms));
    }

    // context_data(group)
    hash.insert("context_type".into(), g.context_type.clone().into());
    let ctx_id_key = match g.context_type.as_str() {
        "Course" => "course_id",
        "Account" => "account_id",
        other => {
            return Err(ProjectionError::Missing(match other {
                _ => "group_json unknown context_type",
            }))
        }
    };
    hash.insert(ctx_id_key.into(), g.context_id.into());

    // context_name
    let context_name = match g.context_type.as_str() {
        "Course" => gr.courses.get(&g.context_id).and_then(|c| c.name.clone()),
        "Account" => gr.accounts.get(&g.context_id).and_then(|a| a.name.clone()),
        _ => None,
    };
    hash.insert("context_name".into(), opt(context_name));

    // avatar_url
    let avatar_url = g
        .avatar_attachment_id
        .and_then(|aid| gr.avatars.get(&aid))
        .map(|att| {
            format!(
                "{}/images/thumbnails/{}/{}",
                view.origin,
                att.id,
                att.uuid.as_deref().unwrap_or("")
            )
        });
    hash.insert("avatar_url".into(), opt(avatar_url));

    // role (only inserted if group.group_category is present)
    if let Some(cat_id) = g.group_category_id {
        if let Some(cat) = gr.categories.get(&cat_id) {
            hash.insert("role".into(), opt(cat.role.clone()));
        }
    }

    // leader
    let leader_val = match g.leader_id {
        Some(lid) => {
            let mut d = view.user_display_json(lid, None, &[])?;
            d.insert(
                "html_url".into(),
                Value::String(format!("{}/groups/{}/users/{lid}", view.origin, g.id)),
            );
            Value::Object(d)
        }
        None => Value::Null,
    };
    hash.insert("leader".into(), leader_val);

    // include[]=users
    if has(opts.includes, "users") {
        let is_read_as_admin = policy_group.is_some_and(|pg| view.p.grants(pg, me, "read_as_admin"));
        let uids = if is_read_as_admin {
            gr.group_users_admin.get(&g.id)
        } else {
            gr.group_users_non_admin.get(&g.id)
        };
        let active_set = gr.group_active_users.get(&g.id);
        let mut arr = Vec::new();
        if let Some(uids) = uids {
            for &uid in uids {
                let mut ujson = view.user_json_for_roster(&UserArgs {
                    user: uid,
                    includes: &[],
                    course: opts.context_course,
                    enrollments: None,
                    excludes: &[],
                }, (g.context_type == "Account").then_some(crate::user::RosterContext::Account(g.account_id)))?;
                if opts.include_inactive_users {
                    if let Some(set) = active_set {
                        ujson.insert("active".into(), set.contains(&uid).into());
                    }
                }
                arr.push(Value::Object(ujson));
            }
        }
        hash.insert("users".into(), Value::Array(arr));
    }

    // include[]=group_category
    if has(opts.includes, "group_category") {
        let val = match g.group_category_id {
            Some(cid) => Value::Object(group_category_json(view, gr, cid, &[], opts.now)?),
            None => Value::Null,
        };
        hash.insert("group_category".into(), val);
    }

    // include[]=favorites
    if has(opts.includes, "favorites") {
        hash.insert("is_favorite".into(), gr.favorites.contains(&g.id).into());
    }

    // include[]=html_url
    if has(opts.includes, "html_url") {
        hash.insert("html_url".into(), Value::String(format!("{}/groups/{}", view.origin, g.id)));
    }

    // SIS fields
    let read_sis = view.account_can(g.root_account_id, "read_sis")
        || view.account_can(g.root_account_id, "manage_sis");
    let manage_sis = view.account_can(g.root_account_id, "manage_sis");
    if read_sis {
        hash.insert("sis_group_id".into(), opt(g.sis_source_id.clone()));
    }
    if manage_sis {
        hash.insert("sis_import_id".into(), opt(g.sis_batch_id));
    }

    // has_submission
    hash.insert("has_submission".into(), gr.has_submission.contains(&g.id).into());

    // concluded: group.context.concluded? || group.context.deleted?
    let concluded = match g.context_type.as_str() {
        "Course" => {
            if let Some(c) = view.p.facts.courses.get(&CourseId(g.context_id)) {
                course_concluded_or_deleted(view, c, opts.now)
            } else {
                gr.courses
                    .get(&g.context_id)
                    .is_some_and(|c| c.workflow_state == "deleted" || c.workflow_state == "completed")
            }
        }
        "Account" => gr
            .accounts
            .get(&g.context_id)
            .is_some_and(|a| a.workflow_state == "deleted"),
        _ => false,
    };
    hash.insert("concluded".into(), concluded.into());

    // include[]=can_access
    if has(opts.includes, "can_access") {
        let Some(pg) = policy_group else {
            return Err(ProjectionError::Missing("group_json can_access without policy group"));
        };
        hash.insert("can_access".into(), view.p.grants(pg, me, "read").into());
    }

    // include[]=can_message
    if has(opts.includes, "can_message") {
        let Some(pg) = policy_group else {
            return Err(ProjectionError::Missing("group_json can_message without policy group"));
        };
        hash.insert("can_message".into(), view.p.grants(pg, me, "send_messages").into());
    }

    // non_collaborative
    hash.insert("non_collaborative".into(), g.non_collaborative.into());

    Ok(hash)
}

fn course_concluded_or_deleted(
    view: &View<'_>,
    c: &canvas_policy::facts::Course,
    now: NaiveDateTime,
) -> bool {
    if matches!(c.state, CourseState::Completed | CourseState::Deleted) {
        return true;
    }
    let end = match c.conclude_at {
        Some(at) if c.restrict_to_dates => Some(at),
        _ => c
            .term
            .and_then(|t| view.p.facts.terms.get(&t))
            .and_then(|t| t.end_at),
    };
    end.is_some_and(|t| t < now)
}

/// `Api::V1::GroupCategory#group_category_json(group_category, user, session, options)`.
pub fn group_category_json(
    view: &View<'_>,
    gr: &GroupRows,
    category_id: i64,
    includes: &[String],
    now: NaiveDateTime,
) -> Json {
    let cat = gr
        .categories
        .get(&category_id)
        .unwrap_or_else(|| panic!("group_category {category_id} not loaded"));
    group_category_row_json(view, gr, cat, includes, now)
}

/// Same as [`group_category_json`] for an unsaved or directly supplied [`GroupCategoryRow`]
/// (e.g. the virtual `"Uncategorized"` category on HTML pages).
pub fn group_category_row_json(
    view: &View<'_>,
    gr: &GroupRows,
    cat: &GroupCategoryRow,
    includes: &[String],
    now: NaiveDateTime,
) -> Json {
    let mut hash = Map::new();
    // API_GROUP_CATEGORY_JSON_OPTS[:only]:
    // id name role self_signup self_signup_end_at group_limit auto_leader created_at
    hash.insert("id".into(), if cat.id == 0 { Value::Null } else { cat.id.into() });
    hash.insert("name".into(), opt(cat.name.clone()));
    hash.insert("role".into(), opt(cat.role.clone()));
    hash.insert("self_signup".into(), opt(cat.self_signup.clone()));
    hash.insert("self_signup_end_at".into(), time(cat.self_signup_end_at));
    hash.insert("group_limit".into(), opt(cat.group_limit));
    hash.insert("auto_leader".into(), opt(cat.auto_leader.clone()));
    hash.insert("created_at".into(), time(cat.created_at));

    // context_data(group_category)
    if let (Some(ct), Some(cid)) = (cat.context_type.as_deref(), cat.context_id) {
        hash.insert("context_type".into(), ct.into());
        let id_key = match ct {
            "Course" => "course_id",
            "Account" => "account_id",
            _ => return Err(ProjectionError::Missing("group_category_json unknown context_type")),
        };
        hash.insert(id_key.into(), cid.into());
    }

    // included_data
    if has(includes, "progress_url") {
        if let Some(p) = gr.category_progress.get(&cat.id) {
            if matches!(
                p.workflow_state.as_str(),
                "queued" | "running" | "waiting_for_external_tool"
            ) {
                hash.insert("progress".into(), progress_json(p, view.origin));
            }
        }
    }
    if has(includes, "groups_count") {
        let cnt = gr.category_groups_count.get(&cat.id).copied().unwrap_or(0);
        hash.insert("groups_count".into(), cnt.into());
    }
    if has(includes, "unassigned_users_count") {
        let cnt = gr.category_unassigned_count.get(&cat.id).copied().unwrap_or(0);
        hash.insert("unassigned_users_count".into(), cnt.into());
    }
    if has(includes, "groups") {
        let gids = gr.category_groups.get(&cat.id).map(Vec::as_slice).unwrap_or(&[]);
        let mut arr = Vec::with_capacity(gids.len());
        let child_opts = GroupJsonOpts {
            includes: &[],
            include_inactive_users: false,
            now,
            context_course: None,
        };
        for &gid in gids {
            arr.push(Value::Object(group_json(view, gr, gid, &child_opts)?));
        }
        hash.insert("groups".into(), Value::Array(arr));
    }

    // group_category_sis
    let read_sis = view.account_can(cat.root_account_id, "read_sis")
        || view.account_can(cat.root_account_id, "manage_sis");
    let manage_sis = view.account_can(cat.root_account_id, "manage_sis");
    if read_sis {
        hash.insert("sis_group_category_id".into(), opt(cat.sis_source_id.clone()));
    }
    if manage_sis {
        hash.insert("sis_import_id".into(), opt(cat.sis_batch_id));
    }

    // group_category_data
    let protected = cat
        .role
        .as_deref()
        .is_some_and(|r| !r.is_empty() && r != "imported");
    let allows_multiple = matches!(cat.role.as_deref(), Some("student_organized" | "communities"));
    let is_member = gr.category_is_member.contains(&cat.id);
    hash.insert("protected".into(), protected.into());
    hash.insert("allows_multiple_memberships".into(), allows_multiple.into());
    hash.insert("is_member".into(), is_member.into());

    Ok(hash)
}

/// `Api::V1::Group#group_membership_json(membership, user, session, options)`.
pub fn group_membership_json(
    view: &View<'_>,
    group: &GroupRow,
    m: &GroupMembershipRow,
    includes: &[String],
    just_created: bool,
) -> Json {
    membership_json(view, group, m.user_id, Some(m), includes, just_created)
}

/// Group#invite_user returns the unsaved member when validation fails,
/// before the auto_join callback can change its workflow state.
pub fn unsaved_invitation_json(view: &View<'_>, group: &GroupRow, user_id: i64) -> Json {
    membership_json(view, group, user_id, None, &[], false)
}

fn membership_json(
    view: &View<'_>,
    group: &GroupRow,
    user_id: i64,
    m: Option<&GroupMembershipRow>,
    includes: &[String],
    just_created: bool,
) -> Json {
    let mut hash = Map::new();
    hash.insert("id".into(), opt(m.map(|m| m.id)));
    hash.insert("group_id".into(), m.map_or(group.id, |m| m.group_id).into());
    hash.insert("user_id".into(), user_id.into());
    hash.insert("workflow_state".into(), m.map_or("invited", |m| &m.workflow_state).into());
    hash.insert("moderator".into(), opt(m.map_or(Some(false), |m| m.moderator)));
    hash.insert("created_at".into(), time(m.map(|m| m.created_at)));

    if has(includes, "just_created") {
        hash.insert("just_created".into(), just_created.into());
    }
    let read_sis = view.account_can(group.root_account_id, "read_sis")
        || view.account_can(group.root_account_id, "manage_sis");
    let manage_sis = view.account_can(group.root_account_id, "manage_sis");
    if read_sis {
        hash.insert("sis_group_id".into(), opt(group.sis_source_id.clone()));
    }
    if manage_sis {
        hash.insert("sis_import_id".into(), opt(m.and_then(|m| m.sis_batch_id)));
    }
    Ok(hash)
}

fn progress_json(p: &ProgressRow, origin: &str) -> Value {
    let mut h = Map::new();
    h.insert("id".into(), json!(p.id));
    h.insert("context_id".into(), json!(p.context_id));
    h.insert("context_type".into(), json!(p.context_type));
    h.insert("user_id".into(), json!(p.user_id));
    h.insert("tag".into(), json!(p.tag));
    h.insert("completion".into(), json!(p.completion));
    h.insert("workflow_state".into(), json!(p.workflow_state));
    h.insert("created_at".into(), time(Some(p.created_at)));
    h.insert("updated_at".into(), time(Some(p.updated_at)));
    h.insert("message".into(), json!(p.message));
    h.insert("url".into(), json!(format!("{origin}/api/v1/progress/{}", p.id)));
    Value::Object(h)
}
