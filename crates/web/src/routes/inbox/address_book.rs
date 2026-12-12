//! `AddressBook::MessageableUser`, `MessageableUser::Calculator`, `SearchHelper`,
//! and `SearchController#recipients` (`GET /api/v1/search/recipients`,
//! `GET /search/recipients`, `GET /api/v1/conversations/find_recipients`).

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_db::PgPool;
use canvas_db::feature_flags::ContextRef;
use canvas_db::inbox_store::{
    self, AccountBrief, CourseBrief, CourseEnrollmentRow, EnrollmentTermBrief, GroupBrief,
    SectionBrief, UserBrief, UserEnrollmentContextRow,
};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{Duration, NaiveDateTime};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use super::serialize::{avatar_url_for_group, avatar_url_for_user, user_short_name};
use super::{Outcome, format_pronouns, parse_local_id, require_inbox_user, str_to_bool};
use crate::api::{self, ApiError, Call, Fallback, Params};
use crate::policy_flags::PolicyFlags;

/// Parsed extended context asset string like `course_5_students`, `section_12`, `group_7`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedContext {
    pub kind: String,
    pub id: i64,
    pub suffix: Option<String>,
}

/// Parse `MessageableUser::Calculator::CONTEXT_RECIPIENT`:
/// `\A(course|section|group|differentiation_tag|discussion_topic)_(\d+)(?:_([a-z_]+))?\z`
pub fn parse_context_recipient(s: &str) -> Option<ParsedContext> {
    let s = s.strip_suffix("_all").unwrap_or(s);
    for kind in [
        "course",
        "section",
        "group",
        "differentiation_tag",
        "discussion_topic",
    ] {
        let Some(rest) = s.strip_prefix(kind).and_then(|r| r.strip_prefix('_')) else {
            continue;
        };
        let (id_part, suffix) = match rest.find('_') {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        if id_part.is_empty() || !id_part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let id = id_part.parse::<i64>().ok()?;
        if let Some(suf) = suffix {
            if suf.is_empty() || !suf.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
                return None;
            }
        }
        return Some(ParsedContext {
            kind: kind.to_string(),
            id,
            suffix: suffix.map(str::to_string),
        });
    }
    None
}

/// `AddressBook.partition_recipients`: returns `(individual_user_ids, context_strings)`.
pub fn partition_recipients(recipients: &[String]) -> (Vec<i64>, Vec<String>) {
    let mut users = Vec::new();
    let mut contexts = Vec::new();
    for r in recipients {
        if !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(id) = r.parse::<i64>() {
                users.push(id);
            }
        } else if parse_context_recipient(r).is_some() {
            contexts.push(r.clone());
        }
    }
    (users, contexts)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CourseVisibility {
    Full,
    Sections,
    Restricted,
}

#[derive(Clone, Debug)]
pub struct CommonContexts {
    /// `course_id -> enrollment types` (course_id 0 = admin account visibility)
    pub courses: IndexMap<i64, Vec<String>>,
    /// `group_id -> ["Member"]`
    pub groups: IndexMap<i64, Vec<String>>,
}

impl CommonContexts {
    pub fn empty() -> Self {
        Self {
            courses: IndexMap::new(),
            groups: IndexMap::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct MessageableUserEntry {
    pub user: UserBrief,
    pub common: CommonContexts,
}

/// Precomputed visibility & context tables for one request's `AddressBook` (`@current_user`).
pub struct AddressBook {
    pub me: i64,
    app: crate::AppState,
    site_admin: i64,
    root_account: i64,
    exclude_pending_temporary: bool,
    pub now: NaiveDateTime,
    pub all_courses: HashMap<i64, CourseBrief>,
    pub course_vis: HashMap<i64, CourseVisibility>,
    /// Visible section IDs per course (for `section_visible_courses`).
    pub visible_sections_by_course: HashMap<i64, Vec<i64>>,
    /// Observed student IDs per course (for `restricted_visibility_courses`).
    pub observed_students_by_course: HashMap<i64, Vec<i64>>,
    /// Course IDs where viewer has a student/student_view enrollment.
    pub student_course_ids: HashSet<i64>,
    /// Observers observing viewer (`@user.observee_enrollments`).
    pub linked_observer_ids: HashSet<i64>,
    /// Accounts where viewer has `:read_roster`.
    pub visible_account_ids: Vec<i64>,
    /// Groups where viewer has full visibility.
    pub fully_visible_group_ids: HashSet<i64>,
    /// Groups in `section_visible_courses` not in `fully_visible_group_ids`.
    pub section_visible_group_ids: HashSet<i64>,
    /// Groups where viewer has `:send_messages` (for Course groups).
    pub group_can_send_messages: HashMap<i64, bool>,
    /// Cached common contexts per user id.
    pub cache: HashMap<i64, CommonContexts>,
    /// Viewer's own enrollments (for `current` vs `concluded`).
    pub my_enrollments: Vec<UserEnrollmentContextRow>,
    /// Viewer's own current collaborative groups.
    pub my_current_group_ids: Vec<i64>,
}

impl AddressBook {
    /// Load viewer's courses, groups, sections, accounts, and policy visibility levels.
    pub async fn load(
        call: &Call,
        me: i64,
        extra_courses: &[i64],
        extra_groups: &[i64],
    ) -> Result<AddressBook, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        let site_admin = crate::site_admin::id(&call.ctx).await?;

        // Feature flag check: temporary_enrollments
        let fenv = Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(call.ctx.domain_root_account.id),
            local: call.ctx.app.test_mode,
        };
        let root_target = Target::existing(&fenv, ContextRef::Account(call.ctx.domain_root_account.id))
            .await?;
        let exclude_pending_temporary = fenv.feature_enabled(&root_target, "temporary_enrollments").await?;

        let my_enrollments = inbox_store::user_enrollments_with_course_state(pool, &[me]).await?;
        let my_groups = inbox_store::user_group_memberships(pool, &[me]).await?;
        let assoc_accounts = inbox_store::user_associated_account_ids(pool, me).await?;
        let linked_obs: HashSet<i64> = inbox_store::linked_observer_ids(pool, me)
            .await?
            .into_iter()
            .collect();

        // participating_current_and_concluded_course_ids
        let mut course_id_set: HashSet<i64> = HashSet::new();
        let mut student_course_ids: HashSet<i64> = HashSet::new();
        for e in &my_enrollments {
            if is_participating_current_or_concluded(e) {
                course_id_set.insert(e.course_id);
                if matches!(e.kind.as_str(), "StudentEnrollment" | "StudentViewEnrollment") {
                    student_course_ids.insert(e.course_id);
                }
            }
        }
        let participating_course_ids: Vec<i64> = course_id_set.iter().copied().collect();
        let mut all_course_ids = participating_course_ids.clone();
        for &cid in extra_courses {
            if !all_course_ids.contains(&cid) {
                all_course_ids.push(cid);
            }
        }
        let courses_vec = inbox_store::find_courses(pool, &all_course_ids).await?;
        let all_courses: HashMap<i64, CourseBrief> = courses_vec
            .iter()
            .filter(|c| course_id_set.contains(&c.id))
            .map(|c| (c.id, c.clone()))
            .collect();

        // Active groups in recent participating courses + user's own active collaborative groups
        let one_month_ago = now - Duration::days(30);
        let recent_course_ids: Vec<i64> = all_courses
            .values()
            .filter(|c| c.conclude_at.is_none_or(|t| t >= one_month_ago))
            .map(|c| c.id)
            .collect();
        let course_groups =
            inbox_store::active_groups_in_courses(pool, &recent_course_ids, None).await?;

        let my_current_group_ids: Vec<i64> = my_groups
            .iter()
            .filter(|g| !g.non_collaborative && g.group_workflow_state != "deleted")
            .map(|g| g.group_id)
            .collect();
        let own_active_group_ids: Vec<i64> = my_groups
            .iter()
            .filter(|g| {
                !g.non_collaborative
                    && g.group_workflow_state != "deleted"
                    && g.course_workflow_state
                        .as_deref()
                        .is_none_or(|ws| ws != "deleted" && ws != "completed")
            })
            .map(|g| g.group_id)
            .collect();

        let mut policy_group_ids: Vec<i64> = course_groups.iter().map(|g| g.id).collect();
        for &gid in own_active_group_ids.iter().chain(extra_groups.iter()) {
            if !policy_group_ids.contains(&gid) {
                policy_group_ids.push(gid);
            }
        }

        // Load policy facts for all relevant courses, groups, and associated accounts
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: assoc_accounts
                .iter()
                .copied()
                .chain([site_admin, call.ctx.domain_root_account.id])
                .map(AccountId)
                .collect(),
            courses: all_course_ids.iter().copied().map(CourseId).collect(),
            groups: policy_group_ids.clone(),
            ..Default::default()
        };
        let facts = load_groups(pool, &scope).await?;
        let mut pflags = PolicyFlags::new(&call.ctx.app.flags);

        // Compute course_visibility, visible_account_ids, and group send_messages via Policy
        let (course_vis, visible_account_ids, group_can_send_messages) = pflags
            .settle(&fenv, |features| {
                let p = Policy::new(&facts, features, now);
                let mut cvis: HashMap<i64, CourseVisibility> = HashMap::new();
                for &cid in &participating_course_ids {
                    let Some(c) = facts.courses.get(&CourseId(cid)) else {
                        continue;
                    };
                    if !p.grants(c, Some(UserId(me)), "send_messages") {
                        cvis.insert(cid, CourseVisibility::Restricted);
                        continue;
                    }
                    // section_visibilities_for(me): non-deleted/rejected/inactive enrollments
                    let vis_rows: Vec<&UserEnrollmentContextRow> = my_enrollments
                        .iter()
                        .filter(|e| {
                            e.course_id == cid
                                && !matches!(
                                    e.workflow_state.as_str(),
                                    "deleted" | "rejected" | "inactive"
                                )
                        })
                        .collect();
                    let limited = !vis_rows.is_empty()
                        && vis_rows.iter().all(|e| e.limit_privileges_to_course_section);
                    cvis.insert(
                        cid,
                        if limited {
                            CourseVisibility::Sections
                        } else {
                            CourseVisibility::Full
                        },
                    );
                }

                let mut vaccs = Vec::new();
                for &aid in &assoc_accounts {
                    if let Some(a) = facts.accounts.get(&AccountId(aid)) {
                        if p.grants(a, Some(UserId(me)), "read_roster") {
                            vaccs.push(aid);
                        }
                    }
                }

                let mut gsend = HashMap::new();
                for &gid in &policy_group_ids {
                    if let Some(g) = facts.group_facts.groups.get(&gid) {
                        gsend.insert(gid, p.grants(g, Some(UserId(me)), "send_messages"));
                    }
                }

                (cvis, vaccs, gsend)
            })
            .await?;

        // Visible sections and observed students per course
        let mut visible_sections_by_course: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut observed_students_by_course: HashMap<i64, Vec<i64>> = HashMap::new();
        for e in &my_enrollments {
            if matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive") {
                continue;
            }
            visible_sections_by_course
                .entry(e.course_id)
                .or_default()
                .push(e.course_section_id);
            if let Some(assoc) = e.associated_user_id {
                observed_students_by_course
                    .entry(e.course_id)
                    .or_default()
                    .push(assoc);
            }
        }
        for v in visible_sections_by_course.values_mut() {
            v.sort_unstable();
            v.dedup();
        }
        for v in observed_students_by_course.values_mut() {
            v.sort_unstable();
            v.dedup();
        }

        // fully_visible_group_ids & section_visible_group_ids
        let mut fully_visible_group_ids: HashSet<i64> = own_active_group_ids.into_iter().collect();
        let mut section_visible_group_ids: HashSet<i64> = HashSet::new();
        for g in &course_groups {
            match course_vis.get(&g.context_id) {
                Some(CourseVisibility::Full) => {
                    fully_visible_group_ids.insert(g.id);
                }
                Some(CourseVisibility::Sections) => {
                    section_visible_group_ids.insert(g.id);
                }
                _ => {}
            }
        }
        for gid in &fully_visible_group_ids {
            section_visible_group_ids.remove(gid);
        }

        Ok(AddressBook {
            me,
            app: call.ctx.app.clone(),
            site_admin,
            root_account: call.ctx.domain_root_account.id,
            exclude_pending_temporary,
            now,
            all_courses,
            course_vis,
            visible_sections_by_course,
            observed_students_by_course,
            student_course_ids,
            linked_observer_ids: linked_obs,
            visible_account_ids,
            fully_visible_group_ids,
            section_visible_group_ids,
            group_can_send_messages,
            cache: HashMap::new(),
            my_enrollments,
            my_current_group_ids,
        })
    }

    /// `AddressBook::MessageableUser#preload_users` (`strict_checks: false`).
    pub async fn preload_users(&mut self, pool: &PgPool, user_ids: &[i64]) -> Result<(), Fallback> {
        let missing: Vec<i64> = user_ids
            .iter()
            .copied()
            .filter(|id| *id != self.me && !self.cache.contains_key(id))
            .collect();
        self.cache.entry(self.me).or_insert_with(CommonContexts::empty);
        if missing.is_empty() {
            return Ok(());
        }
        let loaded = self
            .load_messageable_users(pool, &missing, None, None, false)
            .await?;
        for entry in loaded {
            self.cache.insert(entry.user.id, entry.common);
        }
        for uid in missing {
            self.cache.entry(uid).or_insert_with(CommonContexts::empty);
        }
        Ok(())
    }

    /// `MessageableUser::Calculator#load_messageable_users`.
    pub async fn load_messageable_users(
        &mut self,
        pool: &PgPool,
        user_ids: &[i64],
        admin_context: Option<(&str, i64)>,
        conversation_id: Option<i64>,
        strict_checks: bool,
    ) -> Result<Vec<MessageableUserEntry>, Fallback> {
        if user_ids.is_empty() {
            return Ok(vec![]);
        }
        let mut users = if strict_checks {
            inbox_store::available_users_by_ids(pool, user_ids).await?
        } else {
            let mut u = inbox_store::users_by_ids(pool, user_ids).await?;
            // Include deleted users when strict_checks=false (matching MessageableUser.prepped(include_deleted: !strict_checks))
            u.sort_by_key(|x| x.id);
            u
        };
        if users.is_empty() {
            return Ok(vec![]);
        }

        let mut commons: HashMap<i64, CommonContexts> = users
            .iter()
            .map(|u| (u.id, CommonContexts::empty()))
            .collect();

        let other_ids: Vec<i64> = users
            .iter()
            .map(|u| u.id)
            .filter(|&id| id != self.me)
            .collect();

        if !other_ids.is_empty() {
            // 1. Common courses via visible courses
            let course_ids: Vec<i64> = self.all_courses.keys().copied().collect();
            if !course_ids.is_empty() {
                let rows = inbox_store::enrollments_in_courses(
                    pool,
                    &course_ids,
                    Some(&other_ids),
                    strict_checks,
                    self.exclude_pending_temporary,
                )
                .await?;
                for row in &rows {
                    if self.enrollment_visible(row, strict_checks, true, true, false) {
                        if let Some(c) = commons.get_mut(&row.user_id) {
                            c.courses
                                .entry(row.course_id)
                                .or_default()
                                .push(row.kind.clone());
                        }
                    }
                }
            }

            // 2. Admin context course (if any)
            if let Some((kind, ctx_id)) = admin_context {
                let inc_course = match kind {
                    "course" => Some(ctx_id),
                    "section" => inbox_store::find_section(pool, ctx_id)
                        .await?
                        .map(|s| s.course_id),
                    _ => None,
                };
                if let Some(cid) = inc_course {
                    let missing: Vec<i64> = other_ids
                        .iter()
                        .copied()
                        .filter(|uid| !commons[uid].courses.contains_key(&cid))
                        .collect();
                    if !missing.is_empty() {
                        let rows = inbox_store::enrollments_in_courses(
                            pool,
                            &[cid],
                            Some(&missing),
                            strict_checks,
                            self.exclude_pending_temporary,
                        )
                        .await?;
                        for row in &rows {
                            if enrollment_matches_query_builder(row, strict_checks, true, true) {
                                if let Some(c) = commons.get_mut(&row.user_id) {
                                    c.courses
                                        .entry(row.course_id)
                                        .or_default()
                                        .push(row.kind.clone());
                                }
                            }
                        }
                    }
                }
            }

            // 3. Visible accounts (admin visibility -> course_id 0 => ["FakeEnrollment"])
            if !self.visible_account_ids.is_empty() {
                let acc_users = inbox_store::users_in_accounts(
                    pool,
                    &self.visible_account_ids,
                    Some(&other_ids),
                    strict_checks,
                )
                .await?;
                for u in acc_users {
                    if let Some(c) = commons.get_mut(&u.id) {
                        c.courses
                            .entry(0)
                            .or_default()
                            .push("FakeEnrollment".into());
                    }
                }
            }

            // 4. Common groups via fully_visible_group_ids
            let fv_groups: Vec<i64> = self.fully_visible_group_ids.iter().copied().collect();
            if !fv_groups.is_empty() {
                let members = inbox_store::members_in_groups(
                    pool,
                    &fv_groups,
                    Some(&other_ids),
                    strict_checks,
                )
                .await?;
                for m in members {
                    if let Some(c) = commons.get_mut(&m.user_id) {
                        c.groups.entry(m.group_id).or_default().push("Member".into());
                    }
                }
            }

            // 5. Admin context group
            if let Some(("group", gid)) = admin_context {
                let missing: Vec<i64> = other_ids
                    .iter()
                    .copied()
                    .filter(|uid| !commons[uid].groups.contains_key(&gid))
                    .collect();
                if !missing.is_empty() {
                    let members = inbox_store::members_in_groups(
                        pool,
                        &[gid],
                        Some(&missing),
                        strict_checks,
                    )
                    .await?;
                    for m in members {
                        if let Some(c) = commons.get_mut(&m.user_id) {
                            c.groups.entry(m.group_id).or_default().push("Member".into());
                        }
                    }
                }
            }
        }

        // Keep only messageable users when strict_checks is true
        if strict_checks {
            let questionable: Vec<i64> = users
                .iter()
                .filter(|u| {
                    u.id != self.me
                        && commons[&u.id].courses.is_empty()
                        && commons[&u.id].groups.is_empty()
                })
                .map(|u| u.id)
                .collect();

            let mut allowed_from_conv: HashSet<i64> = HashSet::new();
            if !questionable.is_empty() {
                if let Some(cid) = conversation_id {
                    let cp_uids = inbox_store::conversation_participant_user_ids(pool, cid).await?;
                    if cp_uids.contains(&self.me) {
                        for uid in cp_uids {
                            allowed_from_conv.insert(uid);
                        }
                    }
                }
            }
            let drop_set: HashSet<i64> = questionable
                .into_iter()
                .filter(|uid| !allowed_from_conv.contains(uid))
                .collect();
            users.retain(|u| !drop_set.contains(&u.id));
        }

        let mut out = Vec::with_capacity(users.len());
        for u in users {
            let common = commons.remove(&u.id).unwrap_or_else(CommonContexts::empty);
            self.cache.insert(u.id, common.clone());
            out.push(MessageableUserEntry { user: u, common });
        }
        Ok(out)
    }

    /// `MessageableUser::Calculator#messageable_users_in_context`.
    #[allow(clippy::too_many_arguments)]
    pub async fn users_in_context(
        &mut self,
        pool: &PgPool,
        asset_string: &str,
        admin_context: bool,
        include_concluded: bool,
        strict_checks: bool,
        restrict_to_teacher_recipients: bool,
    ) -> Result<Vec<MessageableUserEntry>, Fallback> {
        let Some(parsed) = parse_context_recipient(asset_string) else {
            return Ok(vec![]);
        };
        let enrollment_types: Option<Vec<String>> = match parsed.suffix.as_deref() {
            Some("admins") => Some(vec![
                "TeacherEnrollment".into(),
                "TaEnrollment".into(),
            ]),
            Some(suf) => Some(vec![format!("{}Enrollment", capitalize_singular(suf))]),
            None if restrict_to_teacher_recipients => Some(vec!["TeacherEnrollment".into()]),
            None => None,
        };

        let result = match parsed.kind.as_str() {
            "course" => {
                self.users_in_course(
                    pool,
                    parsed.id,
                    enrollment_types.as_deref(),
                    admin_context,
                    include_concluded,
                    strict_checks,
                )
                .await?
            }
            "section" => {
                self.users_in_section(
                    pool,
                    parsed.id,
                    enrollment_types.as_deref(),
                    admin_context,
                    include_concluded,
                    strict_checks,
                )
                .await?
            }
            "group" | "differentiation_tag" => {
                self.users_in_group(pool, parsed.id, admin_context, strict_checks)
                    .await?
            }
            "discussion_topic" => {
                self.users_in_discussion(pool, parsed.id, admin_context, include_concluded, strict_checks)
                    .await?
            }
            _ => vec![],
        };

        for entry in &result {
            self.cache.insert(entry.user.id, entry.common.clone());
        }
        Ok(result)
    }

    /// `MessageableUser::Calculator#messageable_users_in_discussion_scope`.
    async fn users_in_discussion(
        &self,
        pool: &PgPool,
        id: i64,
        admin: bool,
        concluded: bool,
        strict: bool,
    ) -> Result<Vec<MessageableUserEntry>, Fallback> {
        let Some((kind, context)) = canvas_db::graphql_w17_discussions::topic_context(pool, id).await? else {
            return Err(Fallback::nil_method("address_book_context_for"));
        };
        let mut scope = GroupScope {
            accounts: vec![AccountId(self.root_account), AccountId(self.site_admin)],
            ..Default::default()
        };
        let mut candidates = match kind.as_str() {
            "Course" => {
                scope.courses.push(CourseId(context));
                self.users_in_course(pool, context, None, admin, concluded, strict).await?
            }
            "Group" => {
                scope.groups.push(context);
                self.users_in_group(pool, context, admin, strict).await?
            }
            _ => return Ok(vec![]),
        };
        if candidates.is_empty() {
            return Ok(vec![]);
        }
        scope.users = candidates.iter().map(|e| UserId(e.user.id)).collect();
        scope.users.push(UserId(self.me));
        let mut facts = load_groups(pool, &scope).await?;
        let cw = canvas_policy::coursework_facts::CourseworkScope {
            discussion_topics: vec![id],
            ..Default::default()
        };
        canvas_policy::coursework_facts::load(pool, &mut facts, &cw).await?;
        let Some(topic) = facts.coursework.discussion_topics.get(&id) else {
            return Ok(vec![]);
        };
        let env = Env {
            pool,
            registry: &self.app.flags,
            site_admin_id: Some(self.site_admin),
            domain_root_account_id: Some(self.root_account),
            local: self.app.test_mode,
        };
        let (sections, visible) = PolicyFlags::new(&self.app.flags)
            .settle(&env, |features| {
                let p = Policy::new(&facts, features, self.now);
                let sections = p.topic_address_book_sections(topic, UserId(self.me));
                let visible: HashSet<_> = candidates.iter().map(|e| e.user.id)
                    .filter(|&uid| p.topic_visible(topic, Some(UserId(uid)))).collect();
                (sections, visible)
            }).await?;
        if let Some(ids) = sections {
            let mut allowed = HashSet::new();
            for sid in ids {
                let users = self.users_in_section(pool, sid, None, admin, concluded, strict).await?;
                allowed.extend(users.into_iter().map(|e| e.user.id));
            }
            candidates.retain(|e| allowed.contains(&e.user.id));
        }
        let ids: Vec<_> = candidates.iter().map(|e| e.user.id).filter(|id| visible.contains(id)).collect();
        Ok(inbox_store::discussion_recipients(pool, &ids).await?.into_iter()
            .map(|user| MessageableUserEntry { user, common: CommonContexts::empty() })
            .collect())
    }

    async fn users_in_course(
        &self,
        pool: &PgPool,
        course_id: i64,
        enrollment_types: Option<&[String]>,
        admin_context: bool,
        include_concluded: bool,
        strict_checks: bool,
    ) -> Result<Vec<MessageableUserEntry>, Fallback> {
        let Some(course) = inbox_store::find_course(pool, course_id).await? else {
            return Ok(vec![]);
        };
        if !admin_context && !self.all_courses.contains_key(&course.id) {
            return Ok(vec![]);
        }
        let user_is_instructor = self.my_enrollments.iter().any(|e| {
            e.course_id == course.id
                && e.workflow_state == "active"
                && matches!(
                    e.kind.as_str(),
                    "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
                )
        });
        let (inc_conc, inc_conc_stu) =
            if admin_context || user_is_instructor || course.workflow_state != "available" {
                (include_concluded, false)
            } else {
                (false, false)
            };

        let rows = inbox_store::enrollments_in_courses(pool, &[course.id], None, strict_checks, self.exclude_pending_temporary).await?;
        // admin_context bypasses the course_index check, not the
        // enrollment visibility clause. A section-limited moderator
        // still sees only their sections when searching a topic.
        let vis = self.course_vis.get(&course.id).copied().unwrap_or(if admin_context {
            CourseVisibility::Full
        } else {
            CourseVisibility::Restricted
        });

        let mut map: IndexMap<i64, MessageableUserEntry> = IndexMap::new();
        for row in rows {
            if !enrollment_matches_query_builder(&row, strict_checks, inc_conc, inc_conc_stu) {
                continue;
            }
            if !self.matches_course_visibility(&row, vis) {
                continue;
            }
            if !self.passes_observer_restriction(&row) {
                continue;
            }
            if let Some(types) = enrollment_types {
                if !types.iter().any(|t| t == &row.kind) {
                    continue;
                }
            }
            let entry = map.entry(row.user_id).or_insert_with(|| MessageableUserEntry {
                user: user_from_enrollment(&row),
                common: CommonContexts::empty(),
            });
            entry
                .common
                .courses
                .entry(row.course_id)
                .or_default()
                .push(row.kind);
        }
        Ok(map.into_values().collect())
    }

    async fn users_in_section(
        &self,
        pool: &PgPool,
        section_id: i64,
        enrollment_types: Option<&[String]>,
        admin_context: bool,
        include_concluded: bool,
        strict_checks: bool,
    ) -> Result<Vec<MessageableUserEntry>, Fallback> {
        let Some(section) = inbox_store::find_section(pool, section_id).await? else {
            return Ok(vec![]);
        };
        let course_known = self.all_courses.contains_key(&section.course_id);
        if !admin_context && !course_known {
            return Ok(vec![]);
        }
        if !admin_context {
            let vis = self.course_vis.get(&section.course_id).copied();
            let allowed = match vis {
                Some(CourseVisibility::Full) => true,
                Some(CourseVisibility::Sections) => self
                    .visible_sections_by_course
                    .get(&section.course_id)
                    .is_some_and(|s| s.contains(&section.id)),
                _ => false,
            };
            if !allowed {
                return Ok(vec![]);
            }
        }

        let rows = inbox_store::enrollments_in_courses(
            pool,
            &[section.course_id],
            None,
            strict_checks,
            self.exclude_pending_temporary,
        )
        .await?;
        let mut map: IndexMap<i64, MessageableUserEntry> = IndexMap::new();
        for row in rows {
            if row.course_section_id != section.id {
                continue;
            }
            if !enrollment_matches_query_builder(&row, strict_checks, include_concluded, false) {
                continue;
            }
            if !self.passes_observer_restriction(&row) {
                continue;
            }
            if let Some(types) = enrollment_types {
                if !types.iter().any(|t| t == &row.kind) {
                    continue;
                }
            }
            let entry = map.entry(row.user_id).or_insert_with(|| MessageableUserEntry {
                user: user_from_enrollment(&row),
                common: CommonContexts::empty(),
            });
            entry
                .common
                .courses
                .entry(row.course_id)
                .or_default()
                .push(row.kind);
        }
        Ok(map.into_values().collect())
    }

    async fn users_in_group(
        &self,
        pool: &PgPool,
        group_id: i64,
        admin_context: bool,
        strict_checks: bool,
    ) -> Result<Vec<MessageableUserEntry>, Fallback> {
        let Some(group) = inbox_store::find_group(pool, group_id).await? else {
            return Ok(vec![]);
        };
        if group.workflow_state == "deleted" {
            return Ok(vec![]);
        }
        let members = inbox_store::members_in_groups(pool, &[group.id], None, strict_checks).await?;
        let member_ids: Vec<i64> = members.iter().map(|m| m.user_id).collect();
        let active_in_context: HashSet<i64> = if group.context_type == "Course" {
            inbox_store::course_active_or_pending_user_ids(pool, group.context_id, &member_ids)
                .await?
                .into_iter()
                .collect()
        } else {
            member_ids.iter().copied().collect()
        };

        if admin_context || self.fully_visible_group_ids.contains(&group.id) {
            if group.context_type == "Course"
                && !self.group_can_send_messages.get(&group.id).copied().unwrap_or(false)
            {
                return Ok(vec![]);
            }
            let mut map: IndexMap<i64, MessageableUserEntry> = IndexMap::new();
            for m in members {
                if !active_in_context.contains(&m.user_id) {
                    continue;
                }
                let entry = map.entry(m.user_id).or_insert_with(|| MessageableUserEntry {
                    user: user_from_member(&m),
                    common: CommonContexts::empty(),
                });
                entry
                    .common
                    .groups
                    .entry(group.id)
                    .or_default()
                    .push("Member".into());
            }
            Ok(map.into_values().collect())
        } else if self.section_visible_group_ids.contains(&group.id) {
            let vis_secs = self
                .visible_sections_by_course
                .get(&group.context_id)
                .cloned()
                .unwrap_or_default();
            let rows = inbox_store::enrollments_in_courses(
                pool,
                &[group.context_id],
                Some(&member_ids),
                strict_checks,
                self.exclude_pending_temporary,
            )
            .await?;
            let mut map: IndexMap<i64, MessageableUserEntry> = IndexMap::new();
            for row in rows {
                if !active_in_context.contains(&row.user_id) {
                    continue;
                }
                if !vis_secs.contains(&row.course_section_id) {
                    continue;
                }
                if !enrollment_matches_query_builder(&row, strict_checks, true, true) {
                    continue;
                }
                if !self.passes_observer_restriction(&row) {
                    continue;
                }
                let entry = map.entry(row.user_id).or_insert_with(|| MessageableUserEntry {
                    user: user_from_enrollment(&row),
                    common: CommonContexts::empty(),
                });
                entry
                    .common
                    .courses
                    .entry(row.course_id)
                    .or_default()
                    .push(row.kind);
                entry
                    .common
                    .groups
                    .entry(group.id)
                    .or_default()
                    .push("Member".into());
            }
            Ok(map.into_values().collect())
        } else {
            Ok(vec![])
        }
    }

    fn enrollment_visible(
        &self,
        row: &CourseEnrollmentRow,
        strict_checks: bool,
        include_concluded: bool,
        include_concluded_students: bool,
        restrict_to_teachers: bool,
    ) -> bool {
        if !enrollment_matches_query_builder(
            row,
            strict_checks,
            include_concluded,
            include_concluded_students,
        ) {
            return false;
        }
        if restrict_to_teachers && row.kind != "TeacherEnrollment" {
            return false;
        }
        let Some(&vis) = self.course_vis.get(&row.course_id) else {
            return false;
        };
        self.matches_course_visibility(row, vis) && self.passes_observer_restriction(row)
    }

    fn matches_course_visibility(&self, row: &CourseEnrollmentRow, vis: CourseVisibility) -> bool {
        match vis {
            CourseVisibility::Full => true,
            CourseVisibility::Sections => self
                .visible_sections_by_course
                .get(&row.course_id)
                .is_some_and(|secs| secs.contains(&row.course_section_id)),
            CourseVisibility::Restricted => {
                matches!(row.kind.as_str(), "TeacherEnrollment" | "TaEnrollment")
                    || row.user_id == self.me
                    || self
                        .observed_students_by_course
                        .get(&row.course_id)
                        .is_some_and(|obs| obs.contains(&row.user_id))
            }
        }
    }

    fn passes_observer_restriction(&self, row: &CourseEnrollmentRow) -> bool {
        if !self.student_course_ids.contains(&row.course_id) {
            return true;
        }
        row.kind != "ObserverEnrollment" || self.linked_observer_ids.contains(&row.user_id)
    }

    /// Global user search (no `context` param): merges `self`, `courses`, `groups`, `accounts`.
    #[allow(clippy::too_many_arguments)]
    async fn search_all_users(
        &mut self,
        pool: &PgPool,
        search: Option<&str>,
        exclude_ids: &HashSet<i64>,
        strict_checks: bool,
        include_concluded: bool,
        restrict_to_teachers: bool,
    ) -> Result<Vec<MessageableUserEntry>, Fallback> {
        let mut by_id: HashMap<i64, MessageableUserEntry> = HashMap::new();

        // 1. self
        if !restrict_to_teachers && !exclude_ids.contains(&self.me) {
            let self_users = if strict_checks {
                inbox_store::available_users_by_ids(pool, &[self.me]).await?
            } else {
                inbox_store::users_by_ids(pool, &[self.me]).await?
            };
            for u in self_users {
                if user_matches_search(&u, search) {
                    by_id.entry(u.id).or_insert_with(|| MessageableUserEntry {
                        user: u,
                        common: CommonContexts::empty(),
                    });
                }
            }
        }

        // 2. courses
        let course_ids: Vec<i64> = self.all_courses.keys().copied().collect();
        if !course_ids.is_empty() {
            let rows =
                inbox_store::enrollments_in_courses(pool, &course_ids, None, strict_checks, self.exclude_pending_temporary).await?;
            for row in rows {
                if exclude_ids.contains(&row.user_id) {
                    continue;
                }
                if !self.enrollment_visible(
                    &row,
                    strict_checks,
                    include_concluded,
                    true,
                    restrict_to_teachers,
                ) {
                    continue;
                }
                let u = user_from_enrollment(&row);
                if !user_matches_search(&u, search) {
                    continue;
                }
                let entry = by_id.entry(u.id).or_insert_with(|| MessageableUserEntry {
                    user: u,
                    common: CommonContexts::empty(),
                });
                let roles = entry.common.courses.entry(row.course_id).or_default();
                if !roles.contains(&row.kind) {
                    roles.push(row.kind);
                }
            }
        }

        // 3. fully visible groups
        let fv_groups: Vec<i64> = self.fully_visible_group_ids.iter().copied().collect();
        if !fv_groups.is_empty() {
            let members =
                inbox_store::members_in_groups(pool, &fv_groups, None, strict_checks).await?;
            for m in members {
                if exclude_ids.contains(&m.user_id) {
                    continue;
                }
                let u = user_from_member(&m);
                if !user_matches_search(&u, search) {
                    continue;
                }
                let entry = by_id.entry(u.id).or_insert_with(|| MessageableUserEntry {
                    user: u,
                    common: CommonContexts::empty(),
                });
                let roles = entry.common.groups.entry(m.group_id).or_default();
                if !roles.iter().any(|r| r == "Member") {
                    roles.push("Member".into());
                }
            }
        }

        // 4. visible accounts
        if !self.visible_account_ids.is_empty() {
            let acc_users = inbox_store::users_in_accounts(
                pool,
                &self.visible_account_ids,
                None,
                strict_checks,
            )
            .await?;
            for u in acc_users {
                if exclude_ids.contains(&u.id) || !user_matches_search(&u, search) {
                    continue;
                }
                let entry = by_id.entry(u.id).or_insert_with(|| MessageableUserEntry {
                    user: u,
                    common: CommonContexts::empty(),
                });
                let roles = entry.common.courses.entry(0).or_default();
                if !roles.iter().any(|r| r == "FakeEnrollment") {
                    roles.push("FakeEnrollment".into());
                }
            }
        }

        // Sort by (sortable_name ICU collation, id)
        let mut entries: Vec<MessageableUserEntry> = by_id.into_values().collect();
        if entries.len() > 1 {
            // Stable pre-sort by id so ICU ties break by user.id
            entries.sort_by_key(|e| e.user.id);
            let keys: Vec<String> = entries
                .iter()
                .map(|e| e.user.sortable_name.clone().unwrap_or_default())
                .collect();
            let order = inbox_store::icu_sort_order(pool, &keys).await?;
            let mut sorted = Vec::with_capacity(entries.len());
            let mut slots: Vec<Option<MessageableUserEntry>> =
                entries.into_iter().map(Some).collect();
            for idx in order {
                if let Some(item) = slots[idx].take() {
                    sorted.push(item);
                }
            }
            entries = sorted;
        }
        for e in &entries {
            self.cache.insert(e.user.id, e.common.clone());
        }
        Ok(entries)
    }
}

// ---------------------------------------------------------------------------
// `SearchController#recipients` handler
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct ContextEntry {
    id: i64,
    kind: &'static str, // "course", "section", "group", "differentiation_tag"
    name: String,
    state: &'static str, // "active", "recently_active", "inactive"
    parent_course: Option<i64>,
    context_name: Option<String>,
    default_section_id: Option<i64>,
    allow_diff_tags: bool,
    permissions: Map<String, Value>,
}

pub async fn recipients_action(call: Call, lang: Option<String>, _xhr: bool) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), false).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let params = &call.params;

    let root = inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let root_settings = Settings::parse(root.settings.as_deref());
    let can_add_pronouns = root_settings.truthy("can_add_pronouns");

    // 1. Optional `user_id` param: `api_find(User, params[:user_id]).id`
    let target_user_id: Option<i64> = match params.get("user_id") {
        None => None,
        Some(raw) => {
            let found = crate::api::find::user_id(pool, root.id, Some(me), raw).await?;
            let Some(id) = found else { return Err(Fallback::NOT_FOUND) };
            if inbox_store::users_by_ids(pool, &[id]).await?.is_empty() {
                return Err(Fallback::NOT_FOUND);
            }
            Some(id)
        }
    };

    // 2. Validate `context` param (`AddressBook.load_context`)
    let raw_context = params.get("context").filter(|s| !s.is_empty());
    let mut valid_context_str: Option<String> = None;
    let mut loaded_context: Option<(String, i64)> = None;
    if let Some(ctx_str) = raw_context {
        if let Some(parsed) = parse_context_recipient(ctx_str) {
            let exists = match parsed.kind.as_str() {
                "course" => inbox_store::find_course(pool, parsed.id).await?.is_some(),
                "section" => inbox_store::find_section(pool, parsed.id).await?.is_some(),
                "group" | "differentiation_tag" => {
                    inbox_store::find_group(pool, parsed.id).await?.is_some()
                }
                "discussion_topic" => canvas_db::graphql_w17_discussions::topic_context(pool, parsed.id)
                    .await?.is_some(),
                _ => false,
            };
            if exists {
                valid_context_str = Some(ctx_str.to_string());
                loaded_context = Some((parsed.kind, parsed.id));
            } else {
                return Ok(call.error(ApiError::NotFound));
            }
        }
    }

    let mut extra_courses = Vec::new();
    let mut extra_groups = Vec::new();
    if let Some((ref k, id)) = loaded_context {
        match k.as_str() {
            "course" => extra_courses.push(id),
            "section" => {
                if let Some(sec) = inbox_store::find_section(pool, id).await? {
                    extra_courses.push(sec.course_id);
                }
            }
            "group" | "differentiation_tag" => {
                extra_groups.push(id);
                if let Some(g) = inbox_store::find_group(pool, id).await? {
                    if g.context_type == "Course" {
                        extra_courses.push(g.context_id);
                    }
                }
            }
            _ => {}
        }
    }

    let mut ab = AddressBook::load(&call, me, &extra_courses, &extra_groups).await?;

    // Check `restrict_student_access` feature flag
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root.id),
        local: call.ctx.app.test_mode,
    };
    let root_target = Target::existing(&fenv, ContextRef::Account(root.id))
        .await?;
    let restrict_student_access = fenv
        .feature_enabled(&root_target, "restrict_student_access")
        .await?;
    let has_student_enrollment = ab
        .my_enrollments
        .iter()
        .any(|e| e.kind == "StudentEnrollment" && e.workflow_state == "active");
    let restrict_to_teachers = restrict_student_access && has_student_enrollment;

    // 3. `user_id` direct lookup path
    if let Some(uid) = target_user_id {
        let from_conv = match params
            .get("from_conversation_id")
            .filter(|s| !s.is_empty())
        {
            Some(raw) => parse_local_id(raw)?,
            None => None,
        };
        let entries = if let Some(ref ctx_str) = valid_context_str {
            let admin_ctx = is_admin_in_context(&call, pool, me, &loaded_context, site_admin).await?;
            ab.users_in_context(pool, ctx_str, admin_ctx, true, true, false)
                .await?
                .into_iter()
                .filter(|e| e.user.id == uid)
                .collect()
        } else {
            ab.load_messageable_users(pool, &[uid], None, from_conv, true)
                .await?
        };
        let mut out = Vec::new();
        for e in &entries {
            out.push(recipient_user_json(
                &e.user,
                &e.common,
                &call,
                &root,
                can_add_pronouns,
                true,
            ).await?);
        }
        return Ok(call.json(Value::Array(out)));
    }

    // 4. Context / Search path
    let search_str = params.get("search");
    if valid_context_str.is_none() && search_str.is_none() {
        return Ok(call.json(json!([])));
    }

    // Parse permissions[]
    let mut requested_perms: Vec<String> = super::param_array(params, "permissions");
    let messageable_only = params.get("messageable_only").is_some_and(str_to_bool);
    if messageable_only && !requested_perms.iter().any(|p| p == "send_messages") {
        requested_perms.push("send_messages".into());
    }

    // Parse type / types[]
    let mut raw_types: Vec<String> = super::param_array(params, "types");
    if raw_types.is_empty() {
        if let Some(t) = params.get("type").filter(|s| !s.is_empty()) {
            raw_types.push(t.to_string());
        }
    }
    let (want_user, want_context_types): (bool, Vec<&'static str>) = if raw_types.is_empty() {
        (true, vec!["course", "section", "group"])
    } else {
        let mut expanded: Vec<&'static str> = Vec::new();
        let mut has_user = false;
        let mut had_context = false;
        for t in &raw_types {
            match t.as_str() {
                "user" => has_user = true,
                "context" => had_context = true,
                "course" => expanded.push("course"),
                "section" => expanded.push("section"),
                "group" => expanded.push("group"),
                "differentiation_tag" => expanded.push("differentiation_tag"),
                _ => {}
            }
        }
        if had_context {
            for k in ["course", "section", "group"] {
                if !expanded.contains(&k) {
                    expanded.push(k);
                }
            }
        }
        (has_user, expanded)
    };

    let exclude_raw = super::param_array(params, "exclude");
    let (exclude_user_vec, exclude_context_vec) = partition_recipients(&exclude_raw);
    let exclude_users: HashSet<i64> = exclude_user_vec.into_iter().collect();
    let exclude_contexts: HashSet<String> = exclude_context_vec.into_iter().collect();

    let synthetic_contexts = params.get("synthetic_contexts").is_some_and(|s| !s.is_empty() && s != "0" && s != "false");
    let include_inactive = params.get("include_inactive").is_some_and(|s| !s.is_empty() && s != "0" && s != "false");
    let include_concluded = params.get("include_concluded").map_or(true, str_to_bool);
    let search_all_contexts = params.get("search_all_contexts").is_some_and(str_to_bool);
    let skip_visibility_checks = params.get("skip_visibility_checks").is_some_and(str_to_bool);

    // Load all contexts (`load_all_contexts`)
    let loaded_contexts = load_all_contexts(
        &call,
        pool,
        &ab,
        &loaded_context,
        &requested_perms,
        site_admin,
    )
    .await?;

    // Build matching contexts
    let mut skip_users = false;
    let context_items: Vec<Value> = if !want_context_types.is_empty() {
        build_matching_contexts(
            pool,
            &mut ab,
            &loaded_contexts,
            valid_context_str.as_deref(),
            search_str,
            &want_context_types,
            &exclude_contexts,
            synthetic_contexts,
            include_inactive,
            messageable_only,
            search_all_contexts,
            restrict_to_teachers,
            &call.origin,
            &mut skip_users,
        )
        .await?
    } else {
        vec![]
    };

    // Build matching users
    let user_items: Vec<MessageableUserEntry> = if want_user && !skip_users {
        if let Some(ref ctx_str) = valid_context_str {
            let admin_ctx = is_admin_in_context(&call, pool, me, &loaded_context, site_admin).await?;
            let all_in_ctx = ab
                .users_in_context(
                    pool,
                    ctx_str,
                    admin_ctx,
                    include_concluded,
                    !skip_visibility_checks,
                    restrict_to_teachers,
                )
                .await?;
            all_in_ctx
                .into_iter()
                .filter(|e| !exclude_users.contains(&e.user.id) && user_matches_search(&e.user, search_str))
                .collect()
        } else {
            ab.search_all_users(
                pool,
                search_str,
                &exclude_users,
                !skip_visibility_checks,
                include_concluded,
                restrict_to_teachers,
            )
            .await?
        }
    } else {
        vec![]
    };

    // Pagination (`BookmarkedCollection`)
    // `params[:per_page] = nil if params[:per_page].to_i <= 0`
    let per_page: usize = match params.get("per_page") {
        None => api::paginate::PER_PAGE as usize,
        Some(raw) => {
            let n = api::paginate::ruby_to_i(raw);
            if n <= 0 {
                api::paginate::PER_PAGE as usize
            } else {
                n.clamp(1, api::paginate::MAX_PER_PAGE) as usize
            }
        }
    };

    let has_ctx_col = !want_context_types.is_empty();
    let has_user_col = want_user && !skip_users;
    let user_col_is_merge = valid_context_str.is_none();

    let (page_items, cur_page_str, next_page_str) = paginate_recipients(
        params,
        per_page,
        has_ctx_col,
        has_user_col,
        user_col_is_merge,
        &context_items,
        &user_items,
    )?;

    let include_avatars = page_items.len() <= 100;
    let mut rendered = Vec::with_capacity(page_items.len());
    for item in page_items {
        match item {
            RecipientItem::Context(v) => rendered.push(v),
            RecipientItem::User(u) => {
                rendered.push(recipient_user_json(
                    &u.user,
                    &u.common,
                    &call,
                    &root,
                    can_add_pronouns,
                    include_avatars,
                ).await?);
            }
        }
    }

    let base_url = format!("{}/api/v1/search/recipients", call.origin);
    let link = build_bookmarked_link_header(&base_url, params, per_page, &cur_page_str, next_page_str.as_deref());
    let res = call.json(Value::Array(rendered));
    Ok(api::with_link(res, &link))
}

enum RecipientItem<'a> {
    Context(Value),
    User(&'a MessageableUserEntry),
}

pub(crate) fn encode_bookmark(val: &Value) -> String {
    format!("bookmark:{}", URL_SAFE_NO_PAD.encode(val.to_string().as_bytes()))
}

pub(crate) fn decode_bookmark(page: &str) -> Result<Option<Value>, Fallback> {
    if page.is_empty() || page == "first" {
        return Ok(None);
    }
    if let Some(rest) = page.strip_prefix("bookmark:") {
        let Ok(bytes) = URL_SAFE_NO_PAD.decode(rest) else {
            return Ok(None);
        };
        let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
            return Ok(None);
        };
        return Ok(Some(val));
    }
    // Numeric page > 1 -> BookmarkedCollection::InvalidPage -> 404
    if page.bytes().all(|b| b.is_ascii_digit()) && api::paginate::ruby_to_i(page) > 1 {
        return Err(Fallback::INVALID_PAGE);
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn paginate_recipients<'a>(
    params: &Params,
    per_page: usize,
    has_ctx_col: bool,
    has_user_col: bool,
    user_col_is_merge: bool,
    contexts: &'a [Value],
    users: &'a [MessageableUserEntry],
) -> Result<(Vec<RecipientItem<'a>>, String, Option<String>), Fallback> {
    let raw_page = params.get("page").unwrap_or("");
    let cur_bm = decode_bookmark(raw_page)?;

    // Determine start offsets in `contexts` and `users`
    let (ctx_start, user_start) = match &cur_bm {
        None => (0usize, 0usize),
        Some(Value::Array(arr)) => {
            let label = arr.first().and_then(|v| v.as_str()).unwrap_or("");
            if label == "contexts" {
                let idx = arr.last().and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                (idx + 1, 0)
            } else if label == "participants" {
                // Leaf bookmark is [sortable_name, id]
                let leaf = arr.last();
                let target_id = leaf
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.get(1))
                    .and_then(|v| v.as_i64());
                let pos = match target_id {
                    Some(tid) => users
                        .iter()
                        .position(|u| u.user.id == tid)
                        .map_or(users.len(), |i| i + 1),
                    None => 0,
                };
                (contexts.len(), pos)
            } else {
                (0, 0)
            }
        }
        _ => (0, 0),
    };

    let mut page: Vec<RecipientItem<'a>> = Vec::with_capacity(per_page);
    let mut last_ctx_idx: Option<usize> = None;
    let mut last_user: Option<&'a MessageableUserEntry> = None;

    let mut ci = ctx_start;
    while has_ctx_col && ci < contexts.len() && page.len() < per_page {
        page.push(RecipientItem::Context(contexts[ci].clone()));
        last_ctx_idx = Some(ci);
        ci += 1;
    }

    let mut ui = user_start;
    while has_user_col && ui < users.len() && page.len() < per_page {
        page.push(RecipientItem::User(&users[ui]));
        last_user = Some(&users[ui]);
        ui += 1;
    }

    let has_more = (has_ctx_col && ci < contexts.len()) || (has_user_col && ui < users.len());
    let cur_page_str = match &cur_bm {
        Some(bm) => encode_bookmark(bm),
        None => "first".into(),
    };
    let next_page_str = if has_more {
        if let Some(u) = last_user {
            let sname = u.user.sortable_name.clone().unwrap_or_default();
            let bm = if user_col_is_merge {
                json!(["participants", "courses:default", [sname, u.user.id]])
            } else {
                json!(["participants", [sname, u.user.id]])
            };
            Some(encode_bookmark(&bm))
        } else if let Some(idx) = last_ctx_idx {
            let bm = if has_user_col && user_col_is_merge {
                json!(["contexts", "contexts", idx])
            } else {
                json!(["contexts", idx])
            };
            Some(encode_bookmark(&bm))
        } else {
            None
        }
    } else {
        None
    };

    Ok((page, cur_page_str, next_page_str))
}

pub(crate) fn build_bookmarked_link_header(
    base_url: &str,
    params: &Params,
    per_page: usize,
    current: &str,
    next: Option<&str>,
) -> String {
    let last = if next.is_none() { Some(current) } else { None };
    let rels: [(&str, Option<&str>); 4] = [
        ("next", next),
        ("last", last),
        ("current", Some(current)),
        ("first", Some("first")),
    ];
    let mut base = format!("{base_url}?");
    let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    let mut size = 0usize;
    let mut kept: Vec<(&str, String)> = Vec::new();
    for (rel, tok) in rels {
        let Some(tok) = tok else { continue };
        let link = format!("{base}page={tok}&per_page={per_page}");
        if size + link.len() > 6 * 1024 {
            break;
        }
        size += link.len();
        kept.push((rel, link));
    }
    ["current", "next", "prev", "first", "last"]
        .iter()
        .filter_map(|r| kept.iter().find(|(k, _)| k == r))
        .map(|(r, link)| format!("<{link}>; rel=\"{r}\""))
        .collect::<Vec<_>>()
        .join(",")
}

struct LoadedContexts {
    courses: HashMap<i64, ContextEntry>,
    sections: HashMap<i64, ContextEntry>,
    groups: HashMap<i64, ContextEntry>,
    diff_tags: HashMap<i64, ContextEntry>,
}

async fn is_admin_in_context(
    call: &Call,
    pool: &canvas_db::PgPool,
    me: i64,
    loaded_context: &Option<(String, i64)>,
    site_admin: i64,
) -> Result<bool, Fallback> {
    let Some((kind, id)) = loaded_context else {
        return Ok(false);
    };
    let (course_id, group_id) = match kind.as_str() {
        "course" => (Some(*id), None),
        "section" => (
            inbox_store::find_section(pool, *id)
                .await?
                .map(|s| s.course_id),
            None,
        ),
        "group" | "differentiation_tag" => (None, Some(*id)),
        "discussion_topic" => match canvas_db::graphql_w17_discussions::topic_context(pool, *id).await? {
            Some((kind, cid)) if kind == "Course" => (Some(cid), None),
            Some((kind, gid)) if kind == "Group" => (None, Some(gid)),
            _ => return Ok(false),
        },
        _ => return Ok(false),
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)],
        courses: course_id.into_iter().map(CourseId).collect(),
        groups: group_id.into_iter().collect(),
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope).await?;
    if kind == "discussion_topic" {
        let cw = canvas_policy::coursework_facts::CourseworkScope {
            discussion_topics: vec![*id],
            ..Default::default()
        };
        canvas_policy::coursework_facts::load(pool, &mut facts, &cw).await?;
    }
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&call.ctx.app.flags);
    let now = call.ctx.clock.now_naive();
    let allowed = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            if kind == "discussion_topic" {
                // AddressBook#admin_context? checks the topic itself.
                facts.coursework.discussion_topics.get(id)
                    .is_some_and(|topic| p.grants(topic, Some(UserId(me)), "read_as_admin"))
            } else if let Some(cid) = course_id {
                facts
                    .courses
                    .get(&CourseId(cid))
                    .is_some_and(|c| p.grants(c, Some(UserId(me)), "read_roster"))
            } else if let Some(gid) = group_id {
                facts
                    .group_facts
                    .groups
                    .get(&gid)
                    .is_some_and(|g| p.grants(g, Some(UserId(me)), "read_roster"))
            } else {
                false
            }
        })
        .await?;
    Ok(allowed)
}

async fn load_all_contexts(
    call: &Call,
    pool: &canvas_db::PgPool,
    ab: &AddressBook,
    loaded_context: &Option<(String, i64)>,
    requested_perms: &[String],
    site_admin: i64,
) -> Result<LoadedContexts, Fallback> {
    let me = ab.me;
    let now = ab.now;
    let one_month_ago = now - Duration::days(30);

    // Determine which courses, sections, groups, diff_tags to populate
    let mut current_courses: Vec<CourseBrief> = Vec::new();
    let mut concluded_courses: Vec<CourseBrief> = Vec::new();
    let mut sections_list: Vec<SectionBrief> = Vec::new();
    let mut groups_list: Vec<GroupBrief> = Vec::new();
    let mut diff_tags_list: Vec<GroupBrief> = Vec::new();

    match loaded_context {
        Some((kind, id)) if kind == "course" => {
            if let Some(c) = inbox_store::find_course(pool, *id).await? {
                current_courses.push(c.clone());
                let all_secs = inbox_store::sections_for_courses(pool, &[c.id]).await?;
                match ab.course_vis.get(&c.id).copied() {
                    Some(CourseVisibility::Full) => sections_list.extend(all_secs),
                    Some(CourseVisibility::Sections) => {
                        let vis = ab
                            .visible_sections_by_course
                            .get(&c.id)
                            .cloned()
                            .unwrap_or_default();
                        sections_list.extend(all_secs.into_iter().filter(|s| vis.contains(&s.id)));
                    }
                    _ => {}
                }
                let gs = inbox_store::active_groups_in_courses(pool, &[c.id], Some(false)).await?;
                groups_list.extend(gs);
                let dts = inbox_store::active_groups_in_courses(pool, &[c.id], Some(true)).await?;
                diff_tags_list.extend(dts);
            }
        }
        Some((kind, id)) if kind == "section" => {
            if let Some(sec) = inbox_store::find_section(pool, *id).await? {
                if let Some(c) = inbox_store::find_course(pool, sec.course_id).await? {
                    current_courses.push(c);
                }
                if ab.course_vis.get(&sec.course_id).copied() != Some(CourseVisibility::Restricted) {
                    sections_list.push(sec);
                }
            }
        }
        Some((kind, id)) if kind == "group" || kind == "differentiation_tag" => {
            if let Some(g) = inbox_store::find_group(pool, *id).await? {
                if g.context_type == "Course" {
                    if let Some(c) = inbox_store::find_course(pool, g.context_id).await? {
                        current_courses.push(c);
                    }
                }
                groups_list.push(g);
            }
        }
        _ => {
            // Default: user's concluded courses, current courses, messageable sections, messageable groups
            let mut cur_ids: HashSet<i64> = HashSet::new();
            let mut conc_ids: HashSet<i64> = HashSet::new();
            for e in &ab.my_enrollments {
                if is_current_enrollment(e) {
                    cur_ids.insert(e.course_id);
                }
                if e.workflow_state == "completed" {
                    conc_ids.insert(e.course_id);
                }
            }
            let cur_vec: Vec<i64> = cur_ids.iter().copied().collect();
            let conc_vec: Vec<i64> = conc_ids.iter().copied().collect();
            concluded_courses = inbox_store::find_courses(pool, &conc_vec).await?;
            current_courses = inbox_store::find_courses(pool, &cur_vec).await?;

            // Messageable sections: sections in fully_visible_courses + user's sections in section_visible_courses,
            // keeping only courses with >1 section (`uncached_messageable_sections`).
            let fv_courses: Vec<i64> = ab
                .course_vis
                .iter()
                .filter(|(_, v)| **v == CourseVisibility::Full)
                .map(|(&id, _)| id)
                .collect();
            let sv_courses: Vec<i64> = ab
                .course_vis
                .iter()
                .filter(|(_, v)| **v == CourseVisibility::Sections)
                .map(|(&id, _)| id)
                .collect();
            let mut sec_course_ids = fv_courses.clone();
            sec_course_ids.extend(&sv_courses);
            let all_secs = inbox_store::sections_for_courses(pool, &sec_course_ids).await?;
            let mut by_course: HashMap<i64, Vec<SectionBrief>> = HashMap::new();
            for s in all_secs {
                let keep = if fv_courses.contains(&s.course_id) {
                    true
                } else {
                    ab.visible_sections_by_course
                        .get(&s.course_id)
                        .is_some_and(|v| v.contains(&s.id))
                };
                if keep {
                    by_course.entry(s.course_id).or_default().push(s);
                }
            }
            for (_, secs) in by_course {
                if secs.len() > 1 {
                    sections_list.extend(secs);
                }
            }

            // Messageable groups: groups in fully_visible_group_ids / section_visible_group_ids that have >=1 available accepted member
            let mut cand_gids: Vec<i64> = ab.fully_visible_group_ids.iter().copied().collect();
            cand_gids.extend(ab.section_visible_group_ids.iter().copied());
            if !cand_gids.is_empty() {
                let members = inbox_store::members_in_groups(pool, &cand_gids, None, true).await?;
                let active_gids: Vec<i64> = members
                    .into_iter()
                    .map(|m| m.group_id)
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect();
                groups_list = inbox_store::find_groups(pool, &active_gids).await?;
            }
        }
    }

    // Load default sections for courses so we know `default_section_id`
    let all_course_ids: Vec<i64> = current_courses
        .iter()
        .chain(concluded_courses.iter())
        .map(|c| c.id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let all_course_sections = inbox_store::sections_for_courses(pool, &all_course_ids).await?;
    let mut default_sec_by_course: HashMap<i64, i64> = HashMap::new();
    for s in &all_course_sections {
        if s.default_section == Some(true) {
            default_sec_by_course.entry(s.course_id).or_insert(s.id);
        }
    }

    // Load policy permissions on courses and groups
    let all_group_ids: Vec<i64> = groups_list
        .iter()
        .chain(diff_tags_list.iter())
        .map(|g| g.id)
        .collect();
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)],
        courses: all_course_ids.iter().copied().map(CourseId).collect(),
        groups: all_group_ids.clone(),
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&call.ctx.app.flags);

    // Filter requested_perms to valid rights on Course / Group so invalid perms (like `foo_bar`) are ignored safely
    let valid_course_perms: Vec<String> = requested_perms
        .iter()
        .filter(|p| canvas_policy::registry::get(p).is_some() || is_known_course_right(p))
        .cloned()
        .collect();
    let valid_group_perms: Vec<String> = requested_perms
        .iter()
        .filter(|p| is_known_group_right(p))
        .cloned()
        .collect();

    let (course_perms_map, course_can_manage_tags, group_perms_map, group_read_map) = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            let mut cp: HashMap<i64, Map<String, Value>> = HashMap::new();
            let mut ctags: HashMap<i64, bool> = HashMap::new();
            for &cid in &all_course_ids {
                let mut m = Map::new();
                if let Some(c) = facts.courses.get(&CourseId(cid)) {
                    for perm in &valid_course_perms {
                        if p.grants(c, Some(UserId(me)), perm) {
                            m.insert(perm.clone(), json!(true));
                        }
                    }
                    ctags.insert(
                        cid,
                        p.grants(c, Some(UserId(me)), "manage_tags_add")
                            || p.grants(c, Some(UserId(me)), "manage_tags_manage")
                            || p.grants(c, Some(UserId(me)), "manage_tags_delete"),
                    );
                }
                cp.insert(cid, m);
            }
            let mut gp: HashMap<i64, Map<String, Value>> = HashMap::new();
            let mut gread: HashMap<i64, bool> = HashMap::new();
            for &gid in &all_group_ids {
                let mut m = Map::new();
                if let Some(g) = facts.group_facts.groups.get(&gid) {
                    gread.insert(gid, p.grants(g, Some(UserId(me)), "read"));
                    for perm in &valid_group_perms {
                        if p.grants(g, Some(UserId(me)), perm) {
                            m.insert(perm.clone(), json!(true));
                        }
                    }
                }
                gp.insert(gid, m);
            }
            (cp, ctags, gp, gread)
        })
        .await?;

    // Load parent context names for groups
    let mut group_course_ids: Vec<i64> = Vec::new();
    let mut group_account_ids: Vec<i64> = Vec::new();
    for g in groups_list.iter().chain(diff_tags_list.iter()) {
        if g.context_type == "Course" {
            group_course_ids.push(g.context_id);
        } else if g.context_type == "Account" {
            group_account_ids.push(g.context_id);
        }
    }
    let cname_map: HashMap<i64, String> = inbox_store::course_names(pool, &group_course_ids)
        .await?
        .into_iter()
        .collect();
    let aname_map: HashMap<i64, String> = inbox_store::account_names(pool, &group_account_ids)
        .await?
        .into_iter()
        .collect();

    // Load accounts for `allow_assign_to_differentiation_tags?`
    let acc_ids: Vec<i64> = current_courses
        .iter()
        .chain(concluded_courses.iter())
        .map(|c| c.account_id)
        .collect();
    let acc_map: HashMap<i64, AccountBrief> = inbox_store::find_accounts(pool, &acc_ids)
        .await?
        .into_iter()
        .map(|a| (a.id, a))
        .collect();

    let mut courses_map: HashMap<i64, ContextEntry> = HashMap::new();
    for c in concluded_courses {
        let state = if c.conclude_at.is_some_and(|t| t < now && t > one_month_ago) {
            "recently_active"
        } else {
            "inactive"
        };
        let allow_dt = acc_map
            .get(&c.account_id)
            .is_some_and(|a| Settings::parse(a.settings.as_deref()).truthy("allow_assign_to_differentiation_tags"));
        courses_map.insert(
            c.id,
            ContextEntry {
                id: c.id,
                kind: "course",
                name: c.name.unwrap_or_default(),
                state,
                parent_course: None,
                context_name: None,
                default_section_id: default_sec_by_course.get(&c.id).copied(),
                allow_diff_tags: allow_dt,
                permissions: course_perms_map.get(&c.id).cloned().unwrap_or_default(),
            },
        );
    }
    for c in current_courses {
        let allow_dt = acc_map
            .get(&c.account_id)
            .is_some_and(|a| Settings::parse(a.settings.as_deref()).truthy("allow_assign_to_differentiation_tags"));
        courses_map.insert(
            c.id,
            ContextEntry {
                id: c.id,
                kind: "course",
                name: c.name.unwrap_or_default(),
                state: "active",
                parent_course: None,
                context_name: None,
                default_section_id: default_sec_by_course.get(&c.id).copied(),
                allow_diff_tags: allow_dt,
                permissions: course_perms_map.get(&c.id).cloned().unwrap_or_default(),
            },
        );
    }

    let mut sections_map: HashMap<i64, ContextEntry> = HashMap::new();
    for s in sections_list {
        let Some(parent) = courses_map.get(&s.course_id) else {
            continue;
        };
        sections_map.insert(
            s.id,
            ContextEntry {
                id: s.id,
                kind: "section",
                name: s.name,
                state: if s.workflow_state != "deleted" {
                    "active"
                } else {
                    "inactive"
                },
                parent_course: Some(s.course_id),
                context_name: Some(parent.name.clone()),
                default_section_id: None,
                allow_diff_tags: false,
                permissions: Map::new(),
            },
        );
    }

    let mut groups_map: HashMap<i64, ContextEntry> = HashMap::new();
    for g in groups_list {
        if loaded_context.as_ref().is_some_and(|(k, _)| k == "group")
            && !group_read_map.get(&g.id).copied().unwrap_or(false)
        {
            continue;
        }
        let ctx_name = if g.context_type == "Course" {
            cname_map.get(&g.context_id).cloned()
        } else if g.context_type == "Account" {
            aname_map.get(&g.context_id).cloned()
        } else {
            None
        };
        groups_map.insert(
            g.id,
            ContextEntry {
                id: g.id,
                kind: "group",
                name: g.name.unwrap_or_default(),
                state: if g.workflow_state != "deleted" {
                    "active"
                } else {
                    "inactive"
                },
                parent_course: (g.context_type == "Course").then_some(g.context_id),
                context_name: ctx_name,
                default_section_id: None,
                allow_diff_tags: false,
                permissions: group_perms_map.get(&g.id).cloned().unwrap_or_default(),
            },
        );
    }

    let mut diff_tags_map: HashMap<i64, ContextEntry> = HashMap::new();
    for g in diff_tags_list {
        if g.context_type == "Course"
            && !course_can_manage_tags
                .get(&g.context_id)
                .copied()
                .unwrap_or(false)
        {
            continue;
        }
        let ctx_name = cname_map.get(&g.context_id).cloned();
        diff_tags_map.insert(
            g.id,
            ContextEntry {
                id: g.id,
                kind: "differentiation_tag",
                name: g.name.unwrap_or_default(),
                state: if g.workflow_state != "deleted" {
                    "active"
                } else {
                    "inactive"
                },
                parent_course: (g.context_type == "Course").then_some(g.context_id),
                context_name: ctx_name,
                default_section_id: None,
                allow_diff_tags: false,
                permissions: group_perms_map.get(&g.id).cloned().unwrap_or_default(),
            },
        );
    }

    Ok(LoadedContexts {
        courses: courses_map,
        sections: sections_map,
        groups: groups_map,
        diff_tags: diff_tags_map,
    })
}

#[allow(clippy::too_many_arguments)]
async fn build_matching_contexts(
    pool: &canvas_db::PgPool,
    ab: &mut AddressBook,
    loaded: &LoadedContexts,
    context_name: Option<&str>,
    search: Option<&str>,
    types: &[&'static str],
    exclude: &HashSet<String>,
    synthetic_contexts: bool,
    include_inactive: bool,
    messageable_only: bool,
    search_all_contexts: bool,
    restrict_to_teachers: bool,
    origin: &str,
    skip_users: &mut bool,
) -> Result<Vec<Value>, Fallback> {
    let avatar_url = avatar_url_for_group(origin);
    let terms: Vec<String> = search
        .unwrap_or("")
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect();

    let mut result: Vec<ContextEntry> = Vec::new();

    if let Some(ctx_name) = context_name {
        if synthetic_contexts {
            if let Some(rest) = ctx_name.strip_prefix("course_") {
                let (cid_str, sub) = match rest.find('_') {
                    Some(i) => (&rest[..i], Some(&rest[i + 1..])),
                    None => (rest, None),
                };
                if let Ok(cid) = cid_str.parse::<i64>() {
                    if let Some(course) = loaded.courses.get(&cid) {
                        if course.state != "inactive" {
                            let sections: Vec<ContextEntry> = loaded
                                .sections
                                .values()
                                .filter(|s| s.parent_course == Some(cid))
                                .cloned()
                                .collect();
                            let groups: Vec<ContextEntry> = loaded
                                .groups
                                .values()
                                .filter(|g| g.parent_course == Some(cid))
                                .cloned()
                                .collect();
                            let dts: Vec<ContextEntry> = loaded
                                .diff_tags
                                .values()
                                .filter(|g| g.parent_course == Some(cid))
                                .cloned()
                                .collect();
                            match sub {
                                None => {
                                    if !terms.is_empty() || search_all_contexts {
                                        result.extend(sections);
                                        result.extend(groups);
                                        result.extend(dts);
                                    } else {
                                        *skip_users = true;
                                        let mut out = synthetic_contexts_for(
                                            pool,
                                            ab,
                                            course,
                                            ctx_name,
                                            origin,
                                            restrict_to_teachers,
                                        )
                                        .await?;
                                        let found_custom = sections
                                            .iter()
                                            .any(|s| Some(s.id) != course.default_section_id);
                                        if found_custom {
                                            out.push(json!({
                                                "id": format!("{ctx_name}_sections"),
                                                "name": "Course Sections",
                                                "item_count": sections.len(),
                                                "type": "context",
                                            }));
                                        }
                                        if !groups.is_empty() {
                                            out.push(json!({
                                                "id": format!("{ctx_name}_groups"),
                                                "name": "Student Groups",
                                                "item_count": groups.len(),
                                                "type": "context",
                                            }));
                                        }
                                        if course.allow_diff_tags && !dts.is_empty() {
                                            out.push(json!({
                                                "id": format!("{ctx_name}_differentiation_tags"),
                                                "name": "Differentiation Tags",
                                                "item_count": dts.len(),
                                                "type": "context",
                                            }));
                                        }
                                        return Ok(out);
                                    }
                                }
                                Some("groups") => {
                                    *skip_users = true;
                                    result = groups;
                                }
                                Some("sections") => {
                                    *skip_users = true;
                                    result = sections;
                                }
                                Some("differentiation_tags") => {
                                    *skip_users = true;
                                    result = dts;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            } else if let Some(sid_str) = ctx_name.strip_prefix("section_") {
                if let Ok(sid) = sid_str.parse::<i64>() {
                    if let Some(section) = loaded.sections.get(&sid) {
                        if section.state != "inactive" && terms.is_empty() {
                            if let Some(cid) = section.parent_course {
                                if let Some(course) = loaded.courses.get(&cid) {
                                    *skip_users = true;
                                    return synthetic_contexts_for(
                                        pool,
                                        ab,
                                        course,
                                        ctx_name,
                                        origin,
                                        restrict_to_teachers,
                                    )
                                    .await;
                                }
                            }
                        }
                    }
                }
            }
        }
    } else if terms.is_empty() {
        result.extend(loaded.courses.values().cloned());
        for &gid in &ab.my_current_group_ids {
            if let Some(g) = loaded.groups.get(&gid) {
                result.push(g.clone());
            }
        }
    } else {
        for &t in types {
            match t {
                "course" => result.extend(loaded.courses.values().cloned()),
                "section" => result.extend(loaded.sections.values().cloned()),
                "group" => result.extend(loaded.groups.values().cloned()),
                "differentiation_tag" => result.extend(loaded.diff_tags.values().cloned()),
                _ => {}
            }
        }
    }

    // Attach inherited permissions for sections and course groups
    for entry in &mut result {
        if entry.kind == "section" {
            if let Some(cid) = entry.parent_course {
                if let Some(c) = loaded.courses.get(&cid) {
                    entry.permissions = c.permissions.clone();
                }
            }
        } else if entry.kind == "group" {
            if let Some(cid) = entry.parent_course {
                if let Some(c) = loaded.courses.get(&cid) {
                    entry.permissions = c.permissions.clone();
                } else {
                    let mut m = Map::new();
                    m.insert("send_messages".into(), json!(true));
                    entry.permissions = m;
                }
            }
        }
    }

    // Filter out excluded, inactive, unmessageable, non-matching search terms
    result.retain(|entry| {
        let asset = format!("{}_{}", entry.kind, entry.id);
        if exclude.contains(&asset) {
            return false;
        }
        if !include_inactive && entry.state == "inactive" {
            return false;
        }
        if messageable_only && !entry.permissions.contains_key("send_messages") {
            return false;
        }
        let lower = entry.name.to_lowercase();
        terms.iter().all(|part| lower.contains(part))
    });

    // Sort: when search present -> (state_rank, type_rank, ICU(name), id); else (ICU(name), id)
    if result.len() > 1 {
        result.sort_by_key(|e| e.id);
        let names: Vec<String> = result.iter().map(|e| e.name.clone()).collect();
        let icu_order = inbox_store::icu_sort_order(pool, &names).await?;
        let mut icu_rank = vec![0usize; result.len()];
        for (rank, orig_idx) in icu_order.into_iter().enumerate() {
            icu_rank[orig_idx] = rank;
        }
        let mut indexed: Vec<(usize, ContextEntry)> = result.into_iter().enumerate().collect();
        let has_search = search.is_some_and(|s| !s.is_empty());
        indexed.sort_by_key(|(idx, e)| {
            let sr = if has_search {
                match e.state {
                    "active" => 0u8,
                    "recently_active" => 1,
                    _ => 2,
                }
            } else {
                0
            };
            let tr = if has_search {
                match e.kind {
                    "course" => 0u8,
                    "section" => 1,
                    "group" => 2,
                    _ => 3,
                }
            } else {
                0
            };
            (sr, tr, icu_rank[*idx], e.id)
        });
        result = indexed.into_iter().map(|(_, e)| e).collect();
    }

    // Count messageable users in each matching context and serialize
    let mut out = Vec::with_capacity(result.len());
    for entry in result {
        let asset = format!("{}_{}", entry.kind, entry.id);
        let users = ab
            .users_in_context(pool, &asset, false, true, true, false)
            .await?;
        let mut obj = Map::new();
        obj.insert("id".into(), json!(asset));
        obj.insert("name".into(), json!(entry.name));
        obj.insert("avatar_url".into(), json!(avatar_url));
        obj.insert("type".into(), json!("context"));
        obj.insert("user_count".into(), json!(users.len()));
        obj.insert("permissions".into(), Value::Object(entry.permissions));
        if context_name.is_none() {
            if let Some(cname) = entry.context_name {
                obj.insert("context_name".into(), json!(cname));
            }
        }
        out.push(Value::Object(obj));
    }
    Ok(out)
}

async fn synthetic_contexts_for(
    pool: &canvas_db::PgPool,
    ab: &mut AddressBook,
    course: &ContextEntry,
    context_str: &str,
    origin: &str,
    restrict_to_teachers: bool,
) -> Result<Vec<Value>, Fallback> {
    let users = ab
        .users_in_context(pool, context_str, false, true, true, restrict_to_teachers)
        .await?;
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    for u in &users {
        if let Some(roles) = u.common.courses.get(&course.id) {
            let uniq: HashSet<&str> = roles.iter().map(String::as_str).collect();
            for r in uniq {
                match r {
                    "TeacherEnrollment" => *counts.entry("TeacherEnrollment").or_default() += 1,
                    "TaEnrollment" => *counts.entry("TaEnrollment").or_default() += 1,
                    "StudentEnrollment" => *counts.entry("StudentEnrollment").or_default() += 1,
                    "ObserverEnrollment" => *counts.entry("ObserverEnrollment").or_default() += 1,
                    _ => {}
                }
            }
        }
    }
    let avatar_url = avatar_url_for_group(origin);
    let mut out = Vec::new();
    let mut push_syn = |suffix: &str, name: &str, role: &str| {
        let cnt = counts.get(role).copied().unwrap_or(0);
        if cnt > 0 {
            let mut obj = Map::new();
            obj.insert("avatar_url".into(), json!(avatar_url));
            obj.insert("type".into(), json!("context"));
            obj.insert("permissions".into(), Value::Object(course.permissions.clone()));
            obj.insert("id".into(), json!(format!("{context_str}_{suffix}")));
            obj.insert("name".into(), json!(name));
            obj.insert("user_count".into(), json!(cnt));
            out.push(Value::Object(obj));
        }
    };
    push_syn("teachers", "Teachers", "TeacherEnrollment");
    push_syn("tas", "Teaching Assistants", "TaEnrollment");
    if !restrict_to_teachers {
        push_syn("students", "Students", "StudentEnrollment");
    }
    push_syn("observers", "Observers", "ObserverEnrollment");
    Ok(out)
}

async fn recipient_user_json(
    user: &UserBrief,
    common: &CommonContexts,
    call: &Call,
    root: &AccountBrief,
    can_add_pronouns: bool,
    include_avatar: bool,
) -> Result<Value, Fallback> {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(user.id));
    obj.insert("name".into(), json!(user_short_name(user)));
    obj.insert("full_name".into(), json!(user.name));
    obj.insert(
        "pronouns".into(),
        format_pronouns(user.pronouns.as_deref(), can_add_pronouns),
    );
    obj.insert("common_courses".into(), common_map_json(&common.courses));
    obj.insert("common_groups".into(), common_map_json(&common.groups));
    if include_avatar {
        obj.insert(
            "avatar_url".into(),
            json!(avatar_url_for_user(user, call, root).await?),
        );
    }
    Ok(Value::Object(obj))
}

pub fn common_map_json(m: &IndexMap<i64, Vec<String>>) -> Value {
    let mut obj = Map::new();
    for (k, v) in m {
        obj.insert(k.to_string(), json!(v));
    }
    Value::Object(obj)
}

// ---------------------------------------------------------------------------
// Predicates matching Enrollment::QueryBuilder & User scopes
// ---------------------------------------------------------------------------

fn is_current_enrollment(e: &UserEnrollmentContextRow) -> bool {
    e.workflow_state == "active"
        && (e.course_workflow_state == "available"
            || (matches!(e.course_workflow_state.as_str(), "created" | "claimed")
                && matches!(
                    e.kind.as_str(),
                    "TeacherEnrollment"
                        | "TaEnrollment"
                        | "DesignerEnrollment"
                        | "StudentViewEnrollment"
                )))
}

fn is_participating_current_or_concluded(e: &UserEnrollmentContextRow) -> bool {
    let current_or_concluded = is_current_enrollment(e) || e.workflow_state == "completed";
    if !current_or_concluded {
        return false;
    }
    // `not_inactive_by_date_ignoring_access`: enrollment_states.state NOT IN ('inactive', 'rejected', 'deleted')
    match e.date_state.as_deref() {
        Some("inactive" | "rejected" | "deleted") => false,
        _ => true,
    }
}

/// `MessageableUser::Calculator.enrollment_conditions` + `Enrollment::QueryBuilder`.
pub fn enrollment_matches_query_builder(
    row: &CourseEnrollmentRow,
    strict_checks: bool,
    include_concluded: bool,
    include_concluded_students: bool,
) -> bool {
    if row.kind == "StudentViewEnrollment" || row.course_workflow_state == "deleted" {
        return false;
    }
    let is_teacher_like = matches!(
        row.kind.as_str(),
        "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
    );
    let is_active = if strict_checks {
        row.workflow_state == "active"
            && (row.course_workflow_state == "available"
                || (matches!(row.course_workflow_state.as_str(), "created" | "claimed")
                    && is_teacher_like))
    } else {
        row.workflow_state == "active"
    };
    let is_invited = if strict_checks {
        row.workflow_state == "invited"
            && (row.course_workflow_state == "available" || is_teacher_like)
    } else {
        matches!(row.workflow_state.as_str(), "invited" | "creation_pending")
    };
    let is_completed = include_concluded
        && row.workflow_state == "completed"
        && (include_concluded_students
            || matches!(row.kind.as_str(), "TeacherEnrollment" | "TaEnrollment"));
    is_active || is_invited || is_completed
}

pub(crate) fn user_matches_search(u: &UserBrief, search: Option<&str>) -> bool {
    let Some(q) = search.filter(|s| !s.trim().is_empty()) else {
        return true;
    };
    let name = u.name.as_deref().unwrap_or("").to_lowercase();
    let short = u.short_name.as_deref().unwrap_or("").to_lowercase();
    q.split_whitespace().all(|part| {
        let p = part.to_lowercase();
        name.contains(&p) || short.contains(&p)
    })
}

fn user_from_enrollment(r: &CourseEnrollmentRow) -> UserBrief {
    UserBrief {
        id: r.user_id,
        name: r.user_name.clone(),
        short_name: r.user_short_name.clone(),
        sortable_name: r.user_sortable_name.clone(),
        uuid: r.user_uuid.clone(),
        pronouns: r.user_pronouns.clone(),
        avatar_image_url: r.user_avatar_image_url.clone(),
        avatar_image_source: r.user_avatar_image_source.clone(),
        avatar_state: r.user_avatar_state.clone(),
        workflow_state: r.user_workflow_state.clone(),
        updated_at: r.user_updated_at,
    }
}

fn user_from_member(m: &inbox_store::GroupMemberRow) -> UserBrief {
    UserBrief {
        id: m.user_id,
        name: m.user_name.clone(),
        short_name: m.user_short_name.clone(),
        sortable_name: m.user_sortable_name.clone(),
        uuid: m.user_uuid.clone(),
        pronouns: m.user_pronouns.clone(),
        avatar_image_url: m.user_avatar_image_url.clone(),
        avatar_image_source: m.user_avatar_image_source.clone(),
        avatar_state: m.user_avatar_state.clone(),
        workflow_state: m.user_workflow_state.clone(),
        updated_at: m.user_updated_at,
    }
}

fn capitalize_singular(s: &str) -> String {
    let singular = match s {
        "teachers" => "teacher",
        "tas" => "ta",
        "students" => "student",
        "observers" => "observer",
        "designers" => "designer",
        other => other.strip_suffix('s').unwrap_or(other),
    };
    let mut chars = singular.chars();
    match chars.next() {
        None => String::new(),
        Some(f) => f.to_uppercase().chain(chars).collect(),
    }
}

fn is_known_course_right(r: &str) -> bool {
    matches!(
        r,
        "read"
            | "read_as_admin"
            | "read_roster"
            | "send_messages"
            | "send_messages_all"
            | "manage_students"
            | "manage_tags_manage"
    )
}

fn is_known_group_right(r: &str) -> bool {
    matches!(
        r,
        "read"
            | "read_roster"
            | "send_messages"
            | "send_messages_all"
            | "update"
            | "delete"
            | "participate_as_student"
    )
}

#[allow(dead_code)]
fn _unused(_: BTreeMap<i64, EnrollmentTermBrief>, _: StatusCode, _: HeaderValue, _: header::HeaderName, _: Response) {}

// ---------------------------------------------------------------------------
// GraphQL bridge helpers (used by `routes/graphql/ops_inbox_outcomes.rs`)
// ---------------------------------------------------------------------------

pub(crate) struct GraphqlRecipientsResult {
    /// Synthetic context searches omit the participants collection. GraphQL
    /// then wraps an empty Array instead of a BookmarkedCollection.
    pub skip_users: bool,
    pub send_messages_all: bool,
    pub contexts: Vec<Value>,
    pub users: Vec<MessageableUserEntry>,
    pub can_add_pronouns: bool,
    pub root: AccountBrief,
}

/// `UserType#recipients(search:, context:)` matching `app/graphql/types/user_type.rb`.
/// Returns `Ok(None)` when `context` refers to a missing record (`RecordNotFound`).
pub(crate) async fn search_for_graphql(
    call: &Call,
    me: i64,
    raw_context: Option<&str>,
    search: Option<&str>,
) -> Result<Option<GraphqlRecipientsResult>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root = inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let can_add_pronouns = Settings::parse(root.settings.as_deref()).truthy("can_add_pronouns");

    let raw_ctx = raw_context.filter(|s| !s.is_empty());
    let mut valid_context_str: Option<String> = None;
    let mut loaded_context: Option<(String, i64)> = None;
    if let Some(ctx_str) = raw_ctx {
        if let Some(parsed) = parse_context_recipient(ctx_str) {
            let exists = match parsed.kind.as_str() {
                "course" => inbox_store::find_course(pool, parsed.id).await?.is_some(),
                "section" => inbox_store::find_section(pool, parsed.id).await?.is_some(),
                "group" | "differentiation_tag" => {
                    inbox_store::find_group(pool, parsed.id).await?.is_some()
                }
                "discussion_topic" => canvas_db::graphql_w17_discussions::topic_context(pool, parsed.id)
                    .await?.is_some(),
                _ => false,
            };
            if exists {
                valid_context_str = Some(ctx_str.to_string());
                loaded_context = Some((parsed.kind, parsed.id));
            } else {
                return Ok(None);
            }
        }
    }

    let mut extra_courses = Vec::new();
    let mut extra_groups = Vec::new();
    if let Some((ref k, id)) = loaded_context {
        match k.as_str() {
            "course" => extra_courses.push(id),
            "section" => {
                if let Some(sec) = inbox_store::find_section(pool, id).await? {
                    extra_courses.push(sec.course_id);
                }
            }
            "group" | "differentiation_tag" => {
                extra_groups.push(id);
                if let Some(g) = inbox_store::find_group(pool, id).await? {
                    if g.context_type == "Course" {
                        extra_courses.push(g.context_id);
                    }
                }
            }
            _ => {}
        }
    }

    let mut ab = AddressBook::load(call, me, &extra_courses, &extra_groups).await?;
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root.id),
        local: call.ctx.app.test_mode,
    };
    let root_target = Target::existing(&fenv, ContextRef::Account(root.id))
        .await?;
    let restrict_student_access = fenv
        .feature_enabled(&root_target, "restrict_student_access")
        .await?;
    let has_student_enrollment = ab.my_enrollments.iter().any(|e| {
        matches!(e.kind.as_str(), "StudentEnrollment" | "StudentViewEnrollment")
            && !matches!(e.workflow_state.as_str(), "rejected" | "inactive" | "deleted")
    });
    let restrict_to_teachers = restrict_student_access && has_student_enrollment;

    let requested_perms = vec!["send_messages".to_string(), "send_messages_all".to_string()];
    let loaded_contexts =
        load_all_contexts(call, pool, &ab, &loaded_context, &requested_perms, site_admin).await?;

    let mut skip_users = false;
    let empty_excl: HashSet<String> = HashSet::new();
    let contexts = build_matching_contexts(
        pool,
        &mut ab,
        &loaded_contexts,
        valid_context_str.as_deref(),
        search,
        &["course", "section", "group"],
        &empty_excl,
        true,
        false,
        true,
        false,
        restrict_to_teachers,
        &call.origin,
        &mut skip_users,
    )
    .await?;

    let users = if !skip_users {
        if let Some(ref ctx_str) = valid_context_str {
            let admin_ctx = is_admin_in_context(call, pool, me, &loaded_context, site_admin).await?;
            let all_in_ctx = ab
                .users_in_context(pool, ctx_str, admin_ctx, false, true, restrict_to_teachers)
                .await?;
            all_in_ctx
                .into_iter()
                .filter(|e| user_matches_search(&e.user, search))
                .collect()
        } else {
            ab.search_all_users(
                pool,
                search,
                &HashSet::new(),
                true,
                false,
                restrict_to_teachers,
            )
            .await?
        }
    } else {
        vec![]
    };

    let send_messages_all = match &loaded_context {
        None => false,
        Some((k, id)) if k == "course" => loaded_contexts
            .courses
            .get(id)
            .is_some_and(|c| c.permissions.contains_key("send_messages_all")),
        Some((k, id)) if k == "section" => loaded_contexts
            .sections
            .get(id)
            .and_then(|s| s.parent_course)
            .and_then(|cid| loaded_contexts.courses.get(&cid))
            .is_some_and(|c| c.permissions.contains_key("send_messages_all")),
        Some((k, id)) if k == "group" || k == "differentiation_tag" => loaded_contexts
            .groups
            .get(id)
            .or_else(|| loaded_contexts.diff_tags.get(id))
            .and_then(|g| g.parent_course)
            .and_then(|cid| loaded_contexts.courses.get(&cid))
            .is_some_and(|c| c.permissions.contains_key("send_messages_all")),
        _ => false,
    };

    Ok(Some(GraphqlRecipientsResult {
        skip_users,
        send_messages_all,
        contexts,
        users,
        can_add_pronouns,
        root,
    }))
}

/// `UserType#total_recipients(context:)` matching `normalize_recipients(recipients: context, context_code: context)&.count || 0`.
pub(crate) async fn total_recipients_for_graphql(
    call: &Call,
    me: i64,
    context: Option<&str>,
) -> Result<i64, Fallback> {
    let Some(ctx_str) = context.filter(|s| !s.is_empty()) else {
        return Ok(0);
    };
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let mut ab = AddressBook::load(call, me, &[], &[]).await?;
    let raw: Vec<_> = ctx_str.trim_end_matches(',').split(',').map(str::to_owned).collect();
    match super::conversations::normalize_for_action(
        call, pool, &mut ab, me, &raw, Some(ctx_str), None, false, false, site_admin,
    ).await? {
        Ok(users) => Ok(users.len() as i64),
        Err(_) => Err(Fallback::NOT_FOUND),
    }
}
