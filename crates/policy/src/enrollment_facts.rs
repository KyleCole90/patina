//! Row types, loader, and course-visibility helpers for `Enrollment`,
//! `CourseSection`, `Group`, and `GroupMembership` policies.

use std::collections::{BTreeSet, HashMap};

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

use crate::facts::{Course, DateState, EnrollmentType, Facts};
use crate::ids::{AccountId, CourseId, RoleId, UserId};
use crate::load::{Scope, load};
use crate::registry::PermissionDef;
use crate::{PermContext, Policy};

/// Scope for loading `GroupFacts` alongside base `Facts`.
#[derive(Clone, Debug, Default)]
pub struct GroupScope {
    pub users: Vec<UserId>,
    pub accounts: Vec<AccountId>,
    pub courses: Vec<CourseId>,
    pub enrollments: Vec<i64>,
    pub course_sections: Vec<i64>,
    pub groups: Vec<i64>,
    pub group_memberships: Vec<i64>,
}

/// Extra rows needed by `Enrollment`, `CourseSection`, `Group`, and
/// `GroupMembership` policy rules. Attached to `Facts` via `group_facts`.
#[derive(Clone, Debug, Default)]
pub struct GroupFacts {
    pub enrollments: HashMap<i64, Enrollment>,
    pub course_enrollments: HashMap<CourseId, Vec<i64>>,
    pub course_sections: HashMap<i64, CourseSection>,
    pub sections_by_course: HashMap<CourseId, Vec<i64>>,
    pub groups: HashMap<i64, Group>,
    pub group_categories: HashMap<i64, GroupCategory>,
    pub group_memberships: HashMap<i64, GroupMembership>,
    pub memberships_by_group: HashMap<i64, Vec<i64>>,
    /// `users.show_user_services` (nullable boolean, nil is falsy in Ruby).
    pub user_show_services: HashMap<UserId, bool>,
    /// `courses.allow_student_organized_groups` (nullable boolean, nil is falsy in Ruby).
    pub course_allow_student_groups: HashMap<CourseId, bool>,
}

#[derive(Clone, Debug)]
pub struct Enrollment {
    pub id: i64,
    pub user: UserId,
    pub course: CourseId,
    pub course_section: i64,
    pub kind: EnrollmentType,
    pub role: RoleId,
    pub workflow_state: String,
    pub date_state: DateState,
    pub restricted_access: bool,
    pub limit_privileges_to_course_section: bool,
    pub is_temporary: bool,
    pub associated_user: Option<UserId>,
}

impl Enrollment {
    pub fn active_by_date(&self) -> bool {
        self.date_state == DateState::Active
    }

    pub fn deleted(&self) -> bool {
        self.workflow_state == "deleted"
    }

    pub fn active_or_pending(&self) -> bool {
        !matches!(
            self.workflow_state.as_str(),
            "rejected" | "completed" | "deleted" | "inactive"
        )
    }
}

#[derive(Clone, Debug)]
pub struct CourseSection {
    pub id: i64,
    pub course: CourseId,
    pub workflow_state: String,
}

impl CourseSection {
    pub fn is_active(&self) -> bool {
        self.workflow_state == "active"
    }

    pub fn not_deleted(&self) -> bool {
        self.workflow_state != "deleted"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupContext {
    Course(CourseId),
    Account(AccountId),
    None,
}

impl GroupContext {
    fn parse(context_type: Option<&str>, context_id: Option<i64>) -> GroupContext {
        match (context_type, context_id) {
            (Some("Course"), Some(id)) => GroupContext::Course(CourseId(id)),
            (Some("Account"), Some(id)) => GroupContext::Account(AccountId(id)),
            _ => GroupContext::None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Group {
    pub id: i64,
    pub context: GroupContext,
    pub group_category: Option<i64>,
    pub leader: Option<UserId>,
    pub non_collaborative: bool,
    pub join_level: Option<String>,
    pub workflow_state: String,
}

#[derive(Clone, Debug)]
pub struct GroupCategory {
    pub id: i64,
    pub context: GroupContext,
    pub role: Option<String>,
    pub self_signup: Option<String>,
    pub self_signup_end_at: Option<NaiveDateTime>,
    pub non_collaborative: bool,
}

impl GroupCategory {
    /// `GroupCategory#communities?`
    pub fn communities(&self) -> bool {
        self.role.as_deref() == Some("communities")
    }

    /// `GroupCategory#student_organized?`
    pub fn student_organized(&self) -> bool {
        self.role.as_deref() == Some("student_organized")
    }

    /// `GroupCategory#allows_multiple_memberships?`
    pub fn allows_multiple_memberships(&self) -> bool {
        self.student_organized() || self.communities()
    }

    /// `GroupCategory#self_signup?`
    pub fn self_signup_present(&self) -> bool {
        self.self_signup.as_deref().is_some_and(|s| !s.is_empty())
    }

    /// `GroupCategory#unrestricted_self_signup?`
    pub fn unrestricted_self_signup(&self) -> bool {
        self.self_signup_present() && self.self_signup.as_deref() != Some("restricted")
    }

    /// `GroupCategory#restricted_self_signup?`
    pub fn restricted_self_signup(&self) -> bool {
        self.self_signup.as_deref() == Some("restricted")
    }
}

#[derive(Clone, Debug)]
pub struct GroupMembership {
    pub id: i64,
    pub group: i64,
    pub user: UserId,
    pub workflow_state: String,
    pub moderator: bool,
}

impl GroupMembership {
    pub fn accepted(&self) -> bool {
        self.workflow_state == "accepted"
    }

    pub fn not_deleted(&self) -> bool {
        self.workflow_state != "deleted"
    }
}

#[derive(FromRow)]
struct EnrollmentDbRow {
    id: i64,
    user_id: i64,
    course_id: i64,
    course_section_id: i64,
    #[sqlx(rename = "type")]
    kind: String,
    role_id: i64,
    workflow_state: String,
    state: Option<String>,
    restricted_access: Option<bool>,
    limit_privileges_to_course_section: bool,
    temporary_enrollment_source_user_id: Option<i64>,
    associated_user_id: Option<i64>,
}

#[derive(FromRow)]
struct GroupDbRow {
    id: i64,
    context_type: String,
    context_id: i64,
    group_category_id: Option<i64>,
    leader_id: Option<i64>,
    non_collaborative: bool,
    join_level: Option<String>,
    workflow_state: String,
}

#[derive(FromRow)]
struct GroupCategoryDbRow {
    id: i64,
    context_type: Option<String>,
    context_id: Option<i64>,
    role: Option<String>,
    self_signup: Option<String>,
    self_signup_end_at: Option<NaiveDateTime>,
    non_collaborative: bool,
}

#[derive(FromRow)]
struct GroupMembershipDbRow {
    id: i64,
    group_id: i64,
    user_id: i64,
    workflow_state: String,
    moderator: Option<bool>,
}

fn uniq_i64(iter: impl IntoIterator<Item = i64>) -> Vec<i64> {
    iter.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

/// The courses `GraphQLNodeLoader.load("User")` checks for a viewer who
/// can't otherwise read `target`: every course both have an enrollment
/// in (any state).
pub async fn node_user_shared_course_ids(pool: &PgPool, viewer: i64, target: i64) -> Result<Vec<CourseId>, sqlx::Error> {
    let rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT DISTINCT e1.course_id FROM public.enrollments e1
         JOIN public.enrollments e2 ON e2.course_id = e1.course_id
         WHERE e1.user_id = $1 AND e2.user_id = $2 ORDER BY 1",
    )
    .bind(target)
    .bind(viewer)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(id,)| CourseId(id)).collect())
}

/// Loads base `Facts` plus `GroupFacts` for all objects reachable from `scope`.
pub async fn load_groups(pool: &PgPool, scope: &GroupScope) -> Result<Facts, sqlx::Error> {
    let mut gf = GroupFacts::default();

    // 1. Seed group ids from scope.groups and scope.group_memberships.
    let mut group_ids: BTreeSet<i64> = scope.groups.iter().copied().collect();
    if !scope.group_memberships.is_empty() {
        let gm_groups: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT group_id FROM public.group_memberships WHERE id = ANY($1)",
        )
        .bind(uniq_i64(scope.group_memberships.iter().copied()))
        .fetch_all(pool)
        .await?;
        group_ids.extend(gm_groups);
    }

    // 2. Load groups.
    let group_id_vec: Vec<i64> = group_ids.iter().copied().collect();
    let group_rows: Vec<GroupDbRow> = if group_id_vec.is_empty() {
        vec![]
    } else {
        sqlx::query_as(
            "SELECT id, context_type, context_id, group_category_id, leader_id,
                    non_collaborative, join_level, workflow_state
             FROM public.groups WHERE id = ANY($1)",
        )
        .bind(&group_id_vec)
        .fetch_all(pool)
        .await?
    };

    let mut category_ids = BTreeSet::new();
    let mut course_ids: BTreeSet<i64> = scope.courses.iter().map(|c| c.0).collect();
    let mut account_ids: BTreeSet<i64> = scope.accounts.iter().map(|a| a.0).collect();
    let mut user_ids: BTreeSet<i64> = scope.users.iter().map(|u| u.0).collect();

    for g in group_rows {
        let ctx = GroupContext::parse(Some(g.context_type.as_str()), Some(g.context_id));
        match ctx {
            GroupContext::Course(c) => {
                course_ids.insert(c.0);
            }
            GroupContext::Account(a) => {
                account_ids.insert(a.0);
            }
            GroupContext::None => {}
        }
        if let Some(cat) = g.group_category_id {
            category_ids.insert(cat);
        }
        if let Some(leader) = g.leader_id {
            user_ids.insert(leader);
        }
        gf.groups.insert(
            g.id,
            Group {
                id: g.id,
                context: ctx,
                group_category: g.group_category_id,
                leader: g.leader_id.map(UserId),
                non_collaborative: g.non_collaborative,
                join_level: g.join_level,
                workflow_state: g.workflow_state,
            },
        );
    }

    // 3. Load group categories.
    let cat_id_vec: Vec<i64> = category_ids.into_iter().collect();
    let cat_rows: Vec<GroupCategoryDbRow> = if cat_id_vec.is_empty() {
        vec![]
    } else {
        sqlx::query_as(
            "SELECT id, context_type, context_id, role, self_signup, self_signup_end_at, non_collaborative
             FROM public.group_categories WHERE id = ANY($1)",
        )
        .bind(&cat_id_vec)
        .fetch_all(pool)
        .await?
    };
    for c in cat_rows {
        let ctx = GroupContext::parse(c.context_type.as_deref(), c.context_id);
        match ctx {
            GroupContext::Course(cid) => {
                course_ids.insert(cid.0);
            }
            GroupContext::Account(aid) => {
                account_ids.insert(aid.0);
            }
            GroupContext::None => {}
        }
        gf.group_categories.insert(
            c.id,
            GroupCategory {
                id: c.id,
                context: ctx,
                role: c.role,
                self_signup: c.self_signup,
                self_signup_end_at: c.self_signup_end_at,
                non_collaborative: c.non_collaborative,
            },
        );
    }

    // 4. Load all group memberships for loaded groups (plus any explicitly scoped memberships).
    let gm_rows: Vec<GroupMembershipDbRow> =
        if group_id_vec.is_empty() && scope.group_memberships.is_empty() {
            vec![]
        } else {
            sqlx::query_as(
                "SELECT id, group_id, user_id, workflow_state, moderator
                 FROM public.group_memberships
                 WHERE group_id = ANY($1) OR id = ANY($2)
                 ORDER BY id",
            )
            .bind(&group_id_vec)
            .bind(uniq_i64(scope.group_memberships.iter().copied()))
            .fetch_all(pool)
            .await?
        };
    for gm in gm_rows {
        user_ids.insert(gm.user_id);
        gf.memberships_by_group
            .entry(gm.group_id)
            .or_default()
            .push(gm.id);
        gf.group_memberships.insert(
            gm.id,
            GroupMembership {
                id: gm.id,
                group: gm.group_id,
                user: UserId(gm.user_id),
                workflow_state: gm.workflow_state,
                moderator: gm.moderator.unwrap_or(false),
            },
        );
    }

    // 5. Discover courses from scoped enrollments and course_sections.
    if !scope.enrollments.is_empty() {
        let enr_courses: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT course_id, user_id FROM public.enrollments WHERE id = ANY($1)",
        )
        .bind(uniq_i64(scope.enrollments.iter().copied()))
        .fetch_all(pool)
        .await?;
        for (c, u) in enr_courses {
            course_ids.insert(c);
            user_ids.insert(u);
        }
    }
    if !scope.course_sections.is_empty() {
        let sec_courses: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT course_id FROM public.course_sections WHERE id = ANY($1)",
        )
        .bind(uniq_i64(scope.course_sections.iter().copied()))
        .fetch_all(pool)
        .await?;
        course_ids.extend(sec_courses);
    }

    // 6. Load all course_sections for those courses.
    let course_id_vec: Vec<i64> = course_ids.iter().copied().collect();
    let sec_rows: Vec<(i64, i64, String)> = if course_id_vec.is_empty() {
        vec![]
    } else {
        sqlx::query_as(
            "SELECT id, course_id, workflow_state
             FROM public.course_sections
             WHERE course_id = ANY($1) OR id = ANY($2)
             ORDER BY id",
        )
        .bind(&course_id_vec)
        .bind(uniq_i64(scope.course_sections.iter().copied()))
        .fetch_all(pool)
        .await?
    };
    for (id, cid, workflow_state) in sec_rows {
        course_ids.insert(cid);
        gf.sections_by_course
            .entry(CourseId(cid))
            .or_default()
            .push(id);
        gf.course_sections.insert(
            id,
            CourseSection {
                id,
                course: CourseId(cid),
                workflow_state,
            },
        );
    }

    // 7. Load all enrollments for those courses (plus any explicitly scoped enrollments).
    let course_id_vec: Vec<i64> = course_ids.iter().copied().collect();
    let enr_rows: Vec<EnrollmentDbRow> =
        if course_id_vec.is_empty() && scope.enrollments.is_empty() {
            vec![]
        } else {
            sqlx::query_as(
                "SELECT e.id, e.user_id, e.course_id, e.course_section_id, e.type, e.role_id,
                        e.workflow_state, s.state, s.restricted_access,
                        e.limit_privileges_to_course_section,
                        e.temporary_enrollment_source_user_id,
                        e.associated_user_id
                 FROM public.enrollments e
                 LEFT JOIN public.enrollment_states s ON s.enrollment_id = e.id
                 WHERE e.course_id = ANY($1) OR e.id = ANY($2)
                 ORDER BY e.id",
            )
            .bind(&course_id_vec)
            .bind(uniq_i64(scope.enrollments.iter().copied()))
            .fetch_all(pool)
            .await?
        };
    for e in enr_rows {
        let Some(kind) = EnrollmentType::parse(&e.kind) else {
            continue;
        };
        user_ids.insert(e.user_id);
        gf.course_enrollments
            .entry(CourseId(e.course_id))
            .or_default()
            .push(e.id);
        gf.enrollments.insert(
            e.id,
            Enrollment {
                id: e.id,
                user: UserId(e.user_id),
                course: CourseId(e.course_id),
                course_section: e.course_section_id,
                kind,
                role: RoleId(e.role_id),
                workflow_state: e.workflow_state,
                date_state: e
                    .state
                    .as_deref()
                    .and_then(DateState::parse)
                    .unwrap_or(DateState::Missing),
                restricted_access: e.restricted_access.unwrap_or(false),
                limit_privileges_to_course_section: e.limit_privileges_to_course_section,
                is_temporary: e.temporary_enrollment_source_user_id.is_some(),
                associated_user: e.associated_user_id.map(UserId),
            },
        );
    }

    // 8. Load courses.allow_student_organized_groups and users.show_user_services.
    if !course_id_vec.is_empty() {
        let rows: Vec<(i64, Option<bool>)> = sqlx::query_as(
            "SELECT id, allow_student_organized_groups FROM public.courses WHERE id = ANY($1)",
        )
        .bind(&course_id_vec)
        .fetch_all(pool)
        .await?;
        for (id, allow) in rows {
            gf.course_allow_student_groups
                .insert(CourseId(id), allow.unwrap_or(false));
        }
    }

    let user_id_vec: Vec<i64> = user_ids.iter().copied().collect();
    if !user_id_vec.is_empty() {
        let rows: Vec<(i64, Option<bool>)> = sqlx::query_as(
            "SELECT id, show_user_services FROM public.users WHERE id = ANY($1)",
        )
        .bind(&user_id_vec)
        .fetch_all(pool)
        .await?;
        for (id, show) in rows {
            gf.user_show_services
                .insert(UserId(id), show.unwrap_or(false));
        }
    }

    // 9. Load base Facts covering every discovered user, account, and course.
    let base_scope = Scope {
        users: user_ids.into_iter().map(UserId).collect(),
        accounts: account_ids.into_iter().map(AccountId).collect(),
        courses: course_ids.into_iter().map(CourseId).collect(),
    };
    let mut facts = load(pool, &base_scope).await?;
    facts.group_facts = gf;
    Ok(facts)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VisibilityLevel {
    Full,
    Limited,
    Sections,
    SectionsLimited,
    Restricted,
}

impl<'a> Policy<'a> {
    pub(crate) fn course_enrollment_rows(
        &self,
        course: CourseId,
    ) -> impl Iterator<Item = &'a Enrollment> {
        let ids = self
            .facts
            .group_facts
            .course_enrollments
            .get(&course)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let map = &self.facts.group_facts.enrollments;
        ids.iter().map(move |id| &map[id])
    }

    /// `Course#account_membership_allows(user, permission)`
    pub(crate) fn course_account_membership_allows(
        &self,
        c: &Course,
        user: Option<UserId>,
        perm: &'static PermissionDef,
    ) -> bool {
        let Some(user) = user else {
            return false;
        };
        let mut accounts: Vec<_> = self
            .facts
            .course_accounts
            .iter()
            .filter(|(id, _)| *id == c.id)
            .map(|(_, a)| *a)
            .collect();
        accounts.extend(self.chain_with_site_admin(c.root_account));
        accounts.retain(|a| self.account(*a).active);
        self.facts
            .account_users
            .iter()
            .filter(|au| au.active && au.user == user && accounts.contains(&au.account))
            .any(|au| self.role_allows(PermContext::Course(c.id), perm, au.role, Some(au.account)))
    }

    /// `Course#section_visibilities_for(user)` (with default `include_concluded: true`).
    pub(crate) fn gf_section_visibilities_for(
        &self,
        c: &Course,
        user: Option<UserId>,
    ) -> Vec<&'a Enrollment> {
        let Some(user) = user else {
            return vec![];
        };
        self.course_enrollment_rows(c.id)
            .filter(|e| {
                e.user == user
                    && !matches!(
                        e.workflow_state.as_str(),
                        "deleted" | "rejected" | "inactive"
                    )
                    && (!e.is_temporary || e.active_by_date())
            })
            .collect()
    }

    /// `Course#enrollment_visibility_level_for(user, visibilities, check_full:)`
    pub(crate) fn gf_enrollment_visibility_level_for(
        &self,
        c: &Course,
        user: Option<UserId>,
        visibilities: &[&Enrollment],
        check_full: bool,
    ) -> VisibilityLevel {
        let has_read_roster = self.grants(c, user, "read_roster");
        let visibility_limited_to_section = !visibilities.is_empty()
            && visibilities
                .iter()
                .all(|e| e.limit_privileges_to_course_section);
        let has_admin = if visibility_limited_to_section || check_full || !has_read_roster {
            [
                "read_as_admin",
                "view_all_grades",
                "manage_grades",
                "manage_students",
                "allow_course_admin_actions",
            ]
            .iter()
            .any(|r| self.grants(c, user, r))
        } else {
            false
        };

        if !has_read_roster && !has_admin {
            return VisibilityLevel::Restricted;
        }
        if visibility_limited_to_section {
            if has_admin {
                VisibilityLevel::Sections
            } else {
                VisibilityLevel::SectionsLimited
            }
        } else if has_admin {
            VisibilityLevel::Full
        } else {
            VisibilityLevel::Limited
        }
    }

    /// `course.students_visible_to(user, include: :priors).where(id: target_user).exists?`
    /// (also `apply_enrollment_visibility(all_student_enrollments, user)`,
    /// `Loaders::CourseVisibleStudentUserIdsLoader`).
    pub fn students_visible_to_priors_contains(
        &self,
        c: &Course,
        user: Option<UserId>,
        target_user: UserId,
    ) -> bool {
        self.visible_student_enrollments(c, user).any(|e| e.user == target_user)
    }

    /// Course#apply_enrollment_visibility for all_student_enrollments.
    /// Keep individual enrollment ids for users in multiple sections.
    pub fn visible_student_enrollments(
        &self,
        c: &Course,
        user: Option<UserId>,
    ) -> impl Iterator<Item = &'a Enrollment> {
        let visibilities = self.gf_section_visibilities_for(c, user);
        let level = self.gf_enrollment_visibility_level_for(c, user, &visibilities, true);
        let can_see_student_view = level == VisibilityLevel::Full
            || visibilities
                .iter()
                .any(|v| v.kind.admin() || v.kind == EnrollmentType::StudentView);

        self.course_enrollment_rows(c.id).filter(move |e| {
            if e.deleted() {
                return false;
            }
            if !matches!(
                e.kind,
                EnrollmentType::Student | EnrollmentType::StudentView
            ) {
                return false;
            }
            if !can_see_student_view && e.kind == EnrollmentType::StudentView {
                return false;
            }
            match level {
                VisibilityLevel::Full | VisibilityLevel::Limited => true,
                VisibilityLevel::Sections | VisibilityLevel::SectionsLimited => visibilities
                    .iter()
                    .any(|v| v.course_section == e.course_section),
                VisibilityLevel::Restricted => {
                    Some(e.user) == user
                        || visibilities
                            .iter()
                            .any(|v| v.associated_user == Some(e.user))
                }
            }
        })
    }

    /// The section filter `Course#apply_enrollment_visibility(scope, user)`
    /// adds for a viewer with `read_roster` or an admin right (so not
    /// `:restricted`): `None` at `:full`/`:limited`, else the viewer's
    /// sections (`:sections`/`:sections_limited`; a section-limited
    /// teacher's `limit_privileges_to_course_section = false` exception
    /// matters only to teacher-type rows, which callers name).
    pub fn enrollment_visibility_sections(&self, c: &Course, user: UserId) -> Option<Vec<i64>> {
        let visibilities = self.gf_section_visibilities_for(c, Some(user));
        match self.gf_enrollment_visibility_level_for(c, Some(user), &visibilities, true) {
            VisibilityLevel::Sections | VisibilityLevel::SectionsLimited => {
                Some(visibilities.iter().map(|v| v.course_section).collect())
            }
            _ => None,
        }
    }

    /// `course.enrollments_visible_to(user, include_concluded: true).where(user_id: target).exists?`
    pub fn enrollments_visible_to_contains(&self, c: &Course, user: UserId, target: UserId) -> bool {
        let visibilities = self.gf_section_visibilities_for(c, Some(user));
        let level = self.gf_enrollment_visibility_level_for(c, Some(user), &visibilities, true);
        let in_sections = |e: &Enrollment| visibilities.iter().any(|v| v.course_section == e.course_section);
        let limited_type = |e: &Enrollment| {
            matches!(
                e.kind,
                EnrollmentType::Student | EnrollmentType::Teacher | EnrollmentType::Ta | EnrollmentType::StudentView
            )
        };
        self.course_enrollment_rows(c.id).any(|e| {
            e.user == target
                && !e.deleted()
                && match level {
                    VisibilityLevel::Full => true,
                    VisibilityLevel::Sections => in_sections(e),
                    VisibilityLevel::Restricted => {
                        e.user == user || visibilities.iter().any(|v| v.associated_user == Some(e.user))
                    }
                    VisibilityLevel::Limited => limited_type(e),
                    VisibilityLevel::SectionsLimited => in_sections(e) && limited_type(e),
                }
        })
    }

    /// `GraphQLNodeLoader.load("User")` once the user loads: `read_full_profile`,
    /// `read`, the viewer themself, or a course in `shared` (every course
    /// both have an enrollment in, any state) where the viewer has
    /// `read_roster` and `enrollments_visible_to` holds the target. The
    /// facts must cover both users and every course in `shared`.
    pub fn node_user_visible(&self, viewer: UserId, target: UserId, shared: &[CourseId]) -> bool {
        let Some(t) = self.facts.users.get(&target) else {
            return false;
        };
        let u = Some(viewer);
        self.grants(t, u, "read_full_profile")
            || self.grants(t, u, "read")
            || viewer == target
            || shared.iter().filter_map(|c| self.facts.courses.get(c)).any(|c| {
                self.grants(c, u, "read_roster") && self.enrollments_visible_to_contains(c, viewer, target)
            })
    }

    /// `course.sections_visible_to(user).where(id: section).exists?`
    pub(crate) fn course_section_visible_to(
        &self,
        c: &Course,
        user: Option<UserId>,
        section: &CourseSection,
    ) -> bool {
        if section.course != c.id || !section.is_active() {
            return false;
        }
        let visibilities = self.gf_section_visibilities_for(c, user);
        let level = self.gf_enrollment_visibility_level_for(c, user, &visibilities, false);
        let restricted_types = |kind: EnrollmentType| {
            matches!(
                kind,
                EnrollmentType::Student | EnrollmentType::StudentView | EnrollmentType::Observer
            )
        };
        if matches!(level, VisibilityLevel::Restricted | VisibilityLevel::Sections)
            || (!visibilities.is_empty() && visibilities.iter().all(|v| restricted_types(v.kind)))
        {
            visibilities.iter().any(|v| v.course_section == section.id)
        } else {
            true
        }
    }
}
