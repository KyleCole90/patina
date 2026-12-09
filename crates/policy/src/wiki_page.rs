//! `Wiki#set_policy` (app/models/wiki.rb) and `WikiPage#set_policy`
//! (app/models/wiki_page.rb), plus their fact types and loader.

use std::collections::{BTreeSet, HashMap};

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

use crate::enrollment_facts::{GroupScope, load_groups};
use crate::facts::{Course, CourseState, EnrollmentType, Facts};
use crate::ids::{AccountId, CourseId, UserId};
use crate::rules::{Model, ObjKey, Rule};
use crate::Policy;

/// Scope for loading `WikiFacts` alongside base + group `Facts`.
#[derive(Clone, Debug, Default)]
pub struct WikiScope {
    pub users: Vec<UserId>,
    pub accounts: Vec<AccountId>,
    pub courses: Vec<CourseId>,
    pub groups: Vec<i64>,
    pub wikis: Vec<i64>,
    pub wiki_pages: Vec<i64>,
}

/// Extra rows needed by `Wiki` and `WikiPage` policy rules.
#[derive(Clone, Debug, Default)]
pub struct WikiFacts {
    pub wikis: HashMap<i64, Wiki>,
    pub wiki_pages: HashMap<i64, WikiPage>,
    pub course_wiki: HashMap<CourseId, CourseWikiSettings>,
    /// Active `assignment_overrides` rows keyed by `wiki_page_id`.
    pub page_overrides: HashMap<i64, Vec<PageOverride>>,
    /// Active `assignment_overrides` rows keyed by `assignment_id` (for graded wiki pages).
    pub assignment_overrides: HashMap<i64, Vec<PageOverride>>,
    /// Graded wiki page's linked assignment dates.
    pub assignments: HashMap<i64, PageAssignment>,
    /// `assignment_override_students` (active) keyed by `assignment_override_id`.
    pub override_students: HashMap<i64, Vec<UserId>>,
    /// Active context_module_tags for wiki pages that `could_be_locked`.
    pub page_module_tags: HashMap<i64, Vec<PageModuleLock>>,
    /// Progression-aware module lock facts for `could_be_locked` wiki pages.
    pub module_locks: crate::module_lock::ModuleLockFacts,
}

/// Detailed result of `WikiPage#low_level_locked_for?(user, check_policies:, deep_check_if_needed:)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WikiPageLockInfo {
    Unlocked,
    UnlockAt {
        asset_string: String,
        unlock_at: NaiveDateTime,
    },
    LockAt {
        asset_string: String,
        lock_at: NaiveDateTime,
    },
    Module {
        asset_string: String,
        module: crate::module_lock::LockedModuleInfo,
    },
    NeedsEvaluation,
}

#[derive(Clone, Debug, Default)]
pub struct CourseWikiSettings {
    pub allow_student_wiki_edits: bool,
    pub default_wiki_editing_roles: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WikiContext {
    Course(CourseId),
    Group(i64),
    None,
}

#[derive(Clone, Debug)]
pub struct Wiki {
    pub id: i64,
    pub context: WikiContext,
}

#[derive(Clone, Debug)]
pub struct WikiPage {
    pub id: i64,
    pub wiki_id: i64,
    pub context: WikiContext,
    pub workflow_state: String,
    pub editing_roles: Option<String>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub assignment_id: Option<i64>,
    pub could_be_locked: bool,
    pub only_visible_to_overrides: bool,
}

impl WikiPage {
    pub fn published(&self) -> bool {
        self.workflow_state == "active"
    }

    pub fn unpublished(&self) -> bool {
        self.workflow_state == "unpublished"
    }
}

#[derive(Clone, Debug)]
pub struct PageAssignment {
    pub id: i64,
    pub course_id: CourseId,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
}

#[derive(Clone, Debug)]
pub struct PageOverride {
    pub id: i64,
    pub set_type: String,
    pub set_id: Option<i64>,
    pub unlock_at: Option<NaiveDateTime>,
    pub unlock_at_overridden: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub lock_at_overridden: bool,
    pub unassign_item: bool,
}

#[derive(Clone, Debug)]
pub struct PageModuleLock {
    pub module_id: i64,
    pub workflow_state: String,
    pub unlock_at: Option<NaiveDateTime>,
    pub has_prerequisites: bool,
    pub require_sequential_progress: bool,
    pub has_completion_requirements: bool,
}

// ============================================================================
// Wiki#set_policy (app/models/wiki.rb)
// ============================================================================

impl Model for Wiki {
    fn rules() -> &'static [Rule<Wiki>] {
        WIKI_RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::Wiki(self.id)
    }
    crate::model_rights!();
}

static WIKI_RULES: &[Rule<Wiki>] = &[
    Rule::Given {
        when: |p, w, u| p.wiki_context_grants(w.context, u, "read"),
        can: &["read"],
    },
    Rule::Given {
        when: |p, w, u| p.wiki_context_grants(w.context, u, "view_unpublished_items"),
        can: &["view_unpublished_items"],
    },
    Rule::Given {
        when: |p, w, u| {
            p.wiki_context_grants(w.context, u, "participate_as_student")
                && p.wiki_context_allow_student_edits(w.context)
        },
        can: &["read", "create_page", "update_page"],
    },
    Rule::Given {
        when: |p, w, u| p.wiki_context_grants(w.context, u, "manage_wiki_create"),
        can: &["read", "create_page", "view_unpublished_items"],
    },
    Rule::Given {
        when: |p, w, u| p.wiki_context_grants(w.context, u, "manage_wiki_delete"),
        can: &["read", "delete_page", "view_unpublished_items"],
    },
    Rule::Given {
        when: |p, w, u| p.wiki_context_grants(w.context, u, "manage_wiki_update"),
        can: &["read", "update", "update_page", "view_unpublished_items"],
    },
    // Pages created by a user without this permission will be automatically published
    Rule::Given {
        when: |p, w, u| {
            p.wiki_context_grants(w.context, u, "manage_wiki_update")
                && !matches!(w.context, WikiContext::Group(_))
        },
        can: &["publish_page"],
    },
    Rule::Given {
        when: |p, w, u| {
            u.is_some()
                && matches!(w.context, WikiContext::Course(_))
                && p.wiki_context_grants(w.context, u, "manage_wiki_update")
        },
        can: &["manage_assign_to"],
    },
];

// ============================================================================
// WikiPage#set_policy (app/models/wiki_page.rb)
// ============================================================================

impl Model for WikiPage {
    fn rules() -> &'static [Rule<WikiPage>] {
        WIKI_PAGE_RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::WikiPage(self.id)
    }
    crate::model_rights!();
}

static WIKI_PAGE_RULES: &[Rule<WikiPage>] = &[
    Rule::Given {
        when: |p, wp, u| p.wiki_page_can_read(wp, u),
        can: &["read"],
    },
    Rule::Given {
        when: |p, wp, u| u.is_some() && p.wiki_page_can_edit(wp, u),
        can: &["update_content", "read_revisions"],
    },
    Rule::Given {
        when: |p, wp, u| u.is_some() && p.grants(p.wiki(wp.wiki_id), u, "create_page"),
        can: &["create"],
    },
    Rule::Given {
        when: |p, wp, u| {
            u.is_some()
                && p.wiki_page_can_edit(wp, u)
                && p.grants(p.wiki(wp.wiki_id), u, "update_page")
        },
        can: &["update", "read_revisions"],
    },
    Rule::Given {
        when: |p, wp, u| {
            u.is_some()
                && p.wiki_page_can_read(wp, u)
                && p.grants(p.wiki(wp.wiki_id), u, "delete_page")
        },
        can: &["delete"],
    },
    Rule::Given {
        when: |p, wp, u| u.is_some() && p.grants(p.wiki(wp.wiki_id), u, "manage_assign_to"),
        can: &["manage_assign_to"],
    },
];

// ============================================================================
// Policy helpers
// ============================================================================

impl<'a> Policy<'a> {
    pub fn wiki(&self, id: i64) -> &'a Wiki {
        self.facts
            .wiki
            .wikis
            .get(&id)
            .unwrap_or_else(|| panic!("wiki {id} not loaded"))
    }

    pub fn wiki_page(&self, id: i64) -> &'a WikiPage {
        self.facts
            .wiki
            .wiki_pages
            .get(&id)
            .unwrap_or_else(|| panic!("wiki_page {id} not loaded"))
    }

    fn wiki_context_grants(&self, ctx: WikiContext, user: Option<UserId>, right: &str) -> bool {
        match ctx {
            WikiContext::Course(c) => {
                Course::right(right).is_some() && self.grants(&self.facts.courses[&c], user, right)
            }
            WikiContext::Group(g) => {
                let grp = self
                    .facts
                    .group_facts
                    .groups
                    .get(&g)
                    .unwrap_or_else(|| panic!("group {g} not loaded"));
                crate::enrollment_facts::Group::right(right).is_some()
                    && self.grants(grp, user, right)
            }
            WikiContext::None => false,
        }
    }

    fn wiki_context_allow_student_edits(&self, ctx: WikiContext) -> bool {
        match ctx {
            WikiContext::Course(c) => self
                .facts
                .wiki
                .course_wiki
                .get(&c)
                .is_some_and(|s| s.allow_student_wiki_edits),
            _ => false,
        }
    }

    /// `WikiPage#can_read_page?(user)`
    pub fn wiki_page_can_read(&self, wp: &WikiPage, user: Option<UserId>) -> bool {
        let wiki = self.wiki(wp.wiki_id);
        let read_wiki = self.grants(wiki, user, "read");
        let read_course_content = match wp.context {
            WikiContext::Course(cid) => {
                self.grants(&self.facts.courses[&cid], user, "read_course_content") || read_wiki
            }
            _ => true,
        };
        if wp.unpublished()
            && self.grants(wiki, user, "view_unpublished_items")
            && read_course_content
        {
            return true;
        }
        wp.published() && read_wiki
    }

    /// `WikiPage#can_edit_page?(user)`
    pub fn wiki_page_can_edit(&self, wp: &WikiPage, user: Option<UserId>) -> bool {
        if !self.wiki_page_can_read(wp, user) {
            return false;
        }
        let wiki = self.wiki(wp.wiki_id);
        if self.grants(wiki, user, "update") {
            return true;
        }
        let roles = self.wiki_page_effective_roles(wp);
        if matches!(wp.context, WikiContext::Course(cid) if self.facts.courses[&cid].state == CourseState::Completed)
        {
            return false;
        }
        let Some(uid) = user else {
            return false;
        };
        // teachers implies all course admins (teachers, TAs, designers)
        if roles.contains(&"teachers") {
            if let WikiContext::Course(cid) = wp.context {
                if self.wiki_course_has_admin(cid, uid) {
                    return true;
                }
            }
        }
        if !self.wiki_page_available_for(wp, Some(uid)) {
            return false;
        }
        if roles.contains(&"students") {
            if let WikiContext::Course(cid) = wp.context {
                if self.wiki_course_includes_student(cid, uid) {
                    return true;
                }
            }
        }
        if roles.contains(&"members") || roles.contains(&"public") {
            match wp.context {
                WikiContext::Course(cid) => {
                    if self.wiki_course_has_active_user(cid, uid) {
                        return true;
                    }
                }
                WikiContext::Group(gid) => {
                    if self.wiki_group_has_user(gid, uid) {
                        return true;
                    }
                }
                WikiContext::None => {}
            }
        }
        false
    }

    /// `WikiPage#effective_roles`
    fn wiki_page_effective_roles<'b>(&'b self, wp: &'b WikiPage) -> Vec<&'b str> {
        let context_roles = match wp.context {
            WikiContext::Course(cid) => self
                .facts
                .wiki
                .course_wiki
                .get(&cid)
                .and_then(|s| s.default_wiki_editing_roles.as_deref()),
            _ => None,
        };
        let default_roles = match wp.context {
            WikiContext::Course(_) => "teachers",
            _ => "members",
        };
        let raw = wp
            .editing_roles
            .as_deref()
            .or(context_roles)
            .unwrap_or(default_roles);
        // Ruby String#split(",") strips trailing empty strings
        let mut roles: Vec<&str> = raw.split(',').collect();
        while roles.last() == Some(&"") {
            roles.pop();
        }
        if roles == ["teachers"] {
            vec![]
        } else {
            roles
        }
    }

    /// `Course#admins.include?(user)`: non-deleted Ta/Teacher/Designer enrollment
    fn wiki_course_has_admin(&self, cid: CourseId, uid: UserId) -> bool {
        self.facts.enrollments.iter().any(|e| {
            e.course == cid && e.user == uid && !e.deleted() && e.kind.admin()
        })
    }

    /// `Course#includes_student?(user)`: student_enrollments scope
    fn wiki_course_includes_student(&self, cid: CourseId, uid: UserId) -> bool {
        self.facts.enrollments.iter().any(|e| {
            e.course == cid
                && e.user == uid
                && matches!(e.kind, EnrollmentType::Student | EnrollmentType::StudentView)
                && !matches!(
                    e.workflow_state.as_str(),
                    "rejected" | "completed" | "deleted" | "inactive"
                )
        })
    }

    /// `Course#active_users.include?(user)`: participating_enrollments (workflow_state = 'active')
    fn wiki_course_has_active_user(&self, cid: CourseId, uid: UserId) -> bool {
        self.facts
            .enrollments
            .iter()
            .any(|e| e.course == cid && e.user == uid && e.workflow_state == "active")
    }

    /// `Group#users.include?(user)`: non-deleted group_membership and non-deleted user
    fn wiki_group_has_user(&self, gid: i64, uid: UserId) -> bool {
        if self.facts.users.get(&uid).is_some_and(|u| u.deleted) {
            return false;
        }
        self.facts
            .group_facts
            .memberships_by_group
            .get(&gid)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .any(|mid| {
                let gm = &self.facts.group_facts.group_memberships[mid];
                gm.user == uid && gm.not_deleted()
            })
    }

    /// `WikiPage#available_for?(user)`
    pub fn wiki_page_available_for(&self, wp: &WikiPage, user: Option<UserId>) -> bool {
        let wiki = self.wiki(wp.wiki_id);
        if self.grants(wiki, user, "update") {
            return true;
        }
        if !(wp.published() || (wp.unpublished() && self.grants(wiki, user, "view_unpublished_items"))) {
            return false;
        }
        !self.wiki_page_locked_for(wp, user, false)
    }

    /// `WikiPage#low_level_locked_for?(user, check_policies:, deep_check_if_needed:)`
    pub fn wiki_page_lock_info(
        &self,
        wp: &WikiPage,
        user: Option<UserId>,
        check_policies: bool,
        deep_check_if_needed: bool,
    ) -> WikiPageLockInfo {
        if check_policies && self.grants(self.wiki(wp.wiki_id), user, "view_unpublished_items") {
            return WikiPageLockInfo::Unlocked;
        }
        let (unlock_at, lock_at, paces) = self.wiki_page_effective_dates(wp, user);
        let date_asset_string = || {
            if let Some(aid) = wp.assignment_id {
                format!("assignment_{aid}")
            } else {
                format!("wiki_page_{}", wp.id)
            }
        };
        if !paces {
            if let Some(u) = unlock_at.filter(|t| *t > self.now()) {
                return WikiPageLockInfo::UnlockAt {
                    asset_string: date_asset_string(),
                    unlock_at: u,
                };
            }
        }
        if wp.could_be_locked {
            match self.item_locked_by_module(
                &self.facts.wiki.module_locks,
                "WikiPage",
                wp.id,
                user,
                deep_check_if_needed,
            ) {
                crate::module_lock::ModuleLockOutcome::Locked(module) => {
                    return WikiPageLockInfo::Module {
                        asset_string: format!("wiki_page_{}", wp.id),
                        module,
                    };
                }
                crate::module_lock::ModuleLockOutcome::NeedsEvaluation => {
                    return WikiPageLockInfo::NeedsEvaluation;
                }
                crate::module_lock::ModuleLockOutcome::Unlocked => {}
            }
        }
        if !paces {
            if let Some(l) = lock_at.filter(|t| *t < self.now()) {
                return WikiPageLockInfo::LockAt {
                    asset_string: date_asset_string(),
                    lock_at: l,
                };
            }
        }
        WikiPageLockInfo::Unlocked
    }

    /// The rest of [`Self::wiki_page_lock_info`] once the module check found the page
    /// unlocked: the `lock_at` lock.
    pub fn wiki_page_lock_after_modules(&self, wp: &WikiPage, user: Option<UserId>) -> WikiPageLockInfo {
        let (_, lock_at, paces) = self.wiki_page_effective_dates(wp, user);
        match lock_at.filter(|t| !paces && *t < self.now()) {
            Some(l) => WikiPageLockInfo::LockAt {
                asset_string: match wp.assignment_id {
                    Some(aid) => format!("assignment_{aid}"),
                    None => format!("wiki_page_{}", wp.id),
                },
                lock_at: l,
            },
            None => WikiPageLockInfo::Unlocked,
        }
    }

    /// `WikiPage#low_level_locked_for?(user, check_policies:)`
    pub fn wiki_page_locked_for(
        &self,
        wp: &WikiPage,
        user: Option<UserId>,
        check_policies: bool,
    ) -> bool {
        !matches!(
            self.wiki_page_lock_info(wp, user, check_policies, false),
            WikiPageLockInfo::Unlocked
        )
    }

    /// Computes effective `(unlock_at, lock_at, course_paces_enabled)` for a WikiPage.
    pub fn wiki_page_effective_dates(
        &self,
        wp: &WikiPage,
        user: Option<UserId>,
    ) -> (Option<NaiveDateTime>, Option<NaiveDateTime>, bool) {
        let (course_id, base_unlock, base_lock, ovs) = if let Some(aid) = wp.assignment_id {
            if let Some(a) = self.facts.wiki.assignments.get(&aid) {
                let ovs = self
                    .facts
                    .wiki
                    .assignment_overrides
                    .get(&aid)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                (Some(a.course_id), a.unlock_at, a.lock_at, ovs)
            } else {
                (None, wp.unlock_at, wp.lock_at, &[][..])
            }
        } else {
            let cid = match wp.context {
                WikiContext::Course(c) => Some(c),
                _ => None,
            };
            let ovs = self
                .facts
                .wiki
                .page_overrides
                .get(&wp.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            (cid, wp.unlock_at, wp.lock_at, ovs)
        };
        let paces = course_id
            .and_then(|cid| self.facts.courses.get(&cid))
            .is_some_and(|c| c.settings.truthy("enable_course_paces"));
        let (Some(cid), Some(uid)) = (course_id, user) else {
            return (base_unlock, base_lock, paces);
        };
        if ovs.is_empty() {
            return (base_unlock, base_lock, paces);
        }
        let matching = self.wiki_matching_overrides(cid, uid, ovs);
        let matching: Vec<&PageOverride> = matching
            .into_iter()
            .take_while(|o| !o.unassign_item)
            .collect();
        if matching.is_empty() {
            return (base_unlock, base_lock, paces);
        }
        // Admin or unenrolled user sees base dates unless only_visible_to_overrides
        let is_admin_or_unenrolled = self.wiki_course_has_admin(cid, uid)
            || !self
                .facts
                .enrollments
                .iter()
                .any(|e| e.course == cid && e.user == uid && !e.deleted());
        let only_ov = if let Some(aid) = wp.assignment_id {
            self.facts
                .wiki
                .assignments
                .get(&aid)
                .is_some_and(|a| a.only_visible_to_overrides)
        } else {
            wp.only_visible_to_overrides
        };
        if is_admin_or_unenrolled && !only_ov {
            return (base_unlock, base_lock, paces);
        }
        let unlock_at = pick_wiki_date(&matching, |o| o.unlock_at_overridden, |o| o.unlock_at, base_unlock, true);
        let lock_at = pick_wiki_date(&matching, |o| o.lock_at_overridden, |o| o.lock_at, base_lock, false);
        (unlock_at, lock_at, paces)
    }

    fn wiki_matching_overrides<'b>(
        &self,
        cid: CourseId,
        uid: UserId,
        ovs: &'b [PageOverride],
    ) -> Vec<&'b PageOverride> {
        let user_sections: Vec<i64> = self
            .facts
            .group_facts
            .course_enrollments
            .get(&cid)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .filter_map(|eid| {
                let e = &self.facts.group_facts.enrollments[eid];
                if e.user == uid && !e.deleted() {
                    Some(e.course_section)
                } else {
                    None
                }
            })
            .collect();
        let mut matched: Vec<&PageOverride> = ovs
            .iter()
            .filter(|o| match o.set_type.as_str() {
                "ADHOC" => self
                    .facts
                    .wiki
                    .override_students
                    .get(&o.id)
                    .is_some_and(|us| us.contains(&uid)),
                "CourseSection" => o.set_id.is_some_and(|sid| user_sections.contains(&sid)),
                "Course" => o.set_id == Some(cid.0),
                _ => false,
            })
            .collect();
        // Priority: ADHOC < CourseSection < Course, then id asc (matching AssignmentOverride)
        matched.sort_by_key(|o| {
            let rank = match o.set_type.as_str() {
                "ADHOC" => 0,
                "CourseSection" => 1,
                "Course" => 2,
                _ => 3,
            };
            (rank, o.id)
        });
        matched
    }

    pub fn wiki_page_locked_by_module(&self, wp: &WikiPage, user: Option<UserId>) -> bool {
        matches!(
            self.item_locked_by_module(
                &self.facts.wiki.module_locks,
                "WikiPage",
                wp.id,
                user,
                false,
            ),
            crate::module_lock::ModuleLockOutcome::Locked(_)
        )
    }
}

/// For unlock_at: earliest (None wins over Some — no restriction is most permissive).
/// For lock_at: latest (None wins over Some — no restriction is most permissive).
fn pick_wiki_date(
    ovs: &[&PageOverride],
    overridden: impl Fn(&PageOverride) -> bool,
    val: impl Fn(&PageOverride) -> Option<NaiveDateTime>,
    base: Option<NaiveDateTime>,
    earliest: bool,
) -> Option<NaiveDateTime> {
    let relevant: Vec<Option<NaiveDateTime>> = ovs
        .iter()
        .filter(|o| overridden(o))
        .map(|o| val(o))
        .collect();
    if relevant.is_empty() {
        return base;
    }
    if relevant.iter().any(Option::is_none) {
        return None;
    }
    if earliest {
        relevant.into_iter().flatten().min()
    } else {
        relevant.into_iter().flatten().max()
    }
}

// ============================================================================
// Loader
// ============================================================================

fn uniq_i64(it: impl IntoIterator<Item = i64>) -> Vec<i64> {
    it.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

#[derive(FromRow)]
struct WikiPageRow {
    id: i64,
    wiki_id: i64,
    context_type: String,
    context_id: i64,
    workflow_state: String,
    editing_roles: Option<String>,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    assignment_id: Option<i64>,
    could_be_locked: Option<bool>,
    only_visible_to_overrides: bool,
}

#[derive(FromRow)]
struct OverrideRow {
    id: i64,
    wiki_page_id: Option<i64>,
    assignment_id: Option<i64>,
    set_type: String,
    set_id: Option<i64>,
    unlock_at: Option<NaiveDateTime>,
    unlock_at_overridden: Option<bool>,
    lock_at: Option<NaiveDateTime>,
    lock_at_overridden: Option<bool>,
    unassign_item: bool,
}

/// Loads `Facts` with `group_facts` and `wiki` facts populated for `scope`.
pub async fn load_wiki(pool: &PgPool, scope: &WikiScope) -> Result<Facts, sqlx::Error> {
    let page_ids = uniq_i64(scope.wiki_pages.iter().copied());
    let page_rows: Vec<WikiPageRow> = if page_ids.is_empty() {
        vec![]
    } else {
        sqlx::query_as(
            "SELECT id, wiki_id, context_type, context_id, workflow_state, editing_roles,
                    unlock_at, lock_at, assignment_id, could_be_locked, only_visible_to_overrides
             FROM public.wiki_pages WHERE id = ANY($1)",
        )
        .bind(&page_ids)
        .fetch_all(pool)
        .await?
    };

    let mut wiki_ids = uniq_i64(
        scope
            .wikis
            .iter()
            .copied()
            .chain(page_rows.iter().map(|r| r.wiki_id)),
    );

    let course_ids_in = uniq_i64(
        scope
            .courses
            .iter()
            .map(|c| c.0)
            .chain(page_rows.iter().filter(|r| r.context_type == "Course").map(|r| r.context_id)),
    );
    let group_ids_in = uniq_i64(
        scope
            .groups
            .iter()
            .copied()
            .chain(page_rows.iter().filter(|r| r.context_type == "Group").map(|r| r.context_id)),
    );

    // Resolve wiki -> course/group ownership and course/group -> wiki_id
    let course_wikis: Vec<(i64, Option<i64>, Option<bool>, Option<String>)> =
        if course_ids_in.is_empty() && wiki_ids.is_empty() {
            vec![]
        } else {
            sqlx::query_as(
                "SELECT id, wiki_id, allow_student_wiki_edits, default_wiki_editing_roles
                 FROM public.courses
                 WHERE id = ANY($1) OR wiki_id = ANY($2)",
            )
            .bind(&course_ids_in)
            .bind(&wiki_ids)
            .fetch_all(pool)
            .await?
        };
    let group_wikis: Vec<(i64, Option<i64>)> =
        if group_ids_in.is_empty() && wiki_ids.is_empty() {
            vec![]
        } else {
            sqlx::query_as(
                "SELECT id, wiki_id FROM public.groups WHERE id = ANY($1) OR wiki_id = ANY($2)",
            )
            .bind(&group_ids_in)
            .bind(&wiki_ids)
            .fetch_all(pool)
            .await?
        };

    for (_, wid, _, _) in &course_wikis {
        if let Some(w) = wid {
            wiki_ids.push(*w);
        }
    }
    for (_, wid) in &group_wikis {
        if let Some(w) = wid {
            wiki_ids.push(*w);
        }
    }
    wiki_ids = uniq_i64(wiki_ids);

    let all_courses: Vec<CourseId> = uniq_i64(
        course_ids_in
            .into_iter()
            .chain(course_wikis.iter().map(|(cid, _, _, _)| *cid)),
    )
    .into_iter()
    .map(CourseId)
    .collect();
    let all_groups = uniq_i64(
        group_ids_in
            .into_iter()
            .chain(group_wikis.iter().map(|(gid, _)| *gid)),
    );

    let gscope = GroupScope {
        users: scope.users.clone(),
        accounts: scope.accounts.clone(),
        courses: all_courses,
        groups: all_groups,
        ..Default::default()
    };
    let mut facts = load_groups(pool, &gscope).await?;

    let mut wf = WikiFacts::default();
    let mut wiki_ctx: HashMap<i64, WikiContext> = HashMap::new();
    for (cid, wid, allow_student, default_roles) in course_wikis {
        wf.course_wiki.insert(
            CourseId(cid),
            CourseWikiSettings {
                allow_student_wiki_edits: allow_student.unwrap_or(false),
                default_wiki_editing_roles: default_roles,
            },
        );
        if let Some(w) = wid {
            wiki_ctx.insert(w, WikiContext::Course(CourseId(cid)));
        }
    }
    for (gid, wid) in group_wikis {
        if let Some(w) = wid {
            wiki_ctx.entry(w).or_insert(WikiContext::Group(gid));
        }
    }
    for wid in &wiki_ids {
        let context = wiki_ctx.get(wid).copied().unwrap_or(WikiContext::None);
        wf.wikis.insert(*wid, Wiki { id: *wid, context });
    }

    let mut assign_ids = Vec::new();
    let mut lockable_page_ids = Vec::new();
    for r in page_rows {
        let context = match r.context_type.as_str() {
            "Course" => WikiContext::Course(CourseId(r.context_id)),
            "Group" => WikiContext::Group(r.context_id),
            _ => WikiContext::None,
        };
        if let Some(aid) = r.assignment_id {
            assign_ids.push(aid);
        }
        let could_be_locked = r.could_be_locked.unwrap_or(false);
        if could_be_locked {
            lockable_page_ids.push(r.id);
        }
        wf.wiki_pages.insert(
            r.id,
            WikiPage {
                id: r.id,
                wiki_id: r.wiki_id,
                context,
                workflow_state: r.workflow_state,
                editing_roles: r.editing_roles,
                unlock_at: r.unlock_at,
                lock_at: r.lock_at,
                assignment_id: r.assignment_id,
                could_be_locked,
                only_visible_to_overrides: r.only_visible_to_overrides,
            },
        );
    }

    assign_ids = uniq_i64(assign_ids);
    if !assign_ids.is_empty() {
        let arows: Vec<(i64, i64, Option<NaiveDateTime>, Option<NaiveDateTime>, bool)> =
            sqlx::query_as(
                "SELECT id, context_id, unlock_at, lock_at, only_visible_to_overrides
                 FROM public.assignments WHERE id = ANY($1)",
            )
            .bind(&assign_ids)
            .fetch_all(pool)
            .await?;
        for (id, cid, unlock_at, lock_at, only_ov) in arows {
            wf.assignments.insert(
                id,
                PageAssignment {
                    id,
                    course_id: CourseId(cid),
                    unlock_at,
                    lock_at,
                    only_visible_to_overrides: only_ov,
                },
            );
        }
    }

    if !page_ids.is_empty() || !assign_ids.is_empty() {
        let ov_rows: Vec<OverrideRow> = sqlx::query_as(
            "SELECT id, wiki_page_id, assignment_id, set_type, set_id,
                    unlock_at, unlock_at_overridden, lock_at, lock_at_overridden, unassign_item
             FROM public.assignment_overrides
             WHERE workflow_state = 'active'
               AND (wiki_page_id = ANY($1) OR assignment_id = ANY($2))
             ORDER BY id",
        )
        .bind(&page_ids)
        .bind(&assign_ids)
        .fetch_all(pool)
        .await?;
        let adhoc_ids: Vec<i64> = ov_rows
            .iter()
            .filter(|o| o.set_type == "ADHOC")
            .map(|o| o.id)
            .collect();
        if !adhoc_ids.is_empty() {
            let srows: Vec<(i64, i64)> = sqlx::query_as(
                "SELECT assignment_override_id, user_id
                 FROM public.assignment_override_students
                 WHERE workflow_state = 'active' AND assignment_override_id = ANY($1)",
            )
            .bind(&adhoc_ids)
            .fetch_all(pool)
            .await?;
            for (oid, uid) in srows {
                wf.override_students.entry(oid).or_default().push(UserId(uid));
            }
        }
        for o in ov_rows {
            let po = PageOverride {
                id: o.id,
                set_type: o.set_type,
                set_id: o.set_id,
                unlock_at: o.unlock_at,
                unlock_at_overridden: o.unlock_at_overridden.unwrap_or(false),
                lock_at: o.lock_at,
                lock_at_overridden: o.lock_at_overridden.unwrap_or(false),
                unassign_item: o.unassign_item,
            };
            if let Some(pid) = o.wiki_page_id {
                wf.page_overrides.entry(pid).or_default().push(po.clone());
            }
            if let Some(aid) = o.assignment_id {
                wf.assignment_overrides.entry(aid).or_default().push(po);
            }
        }
    }

    if !lockable_page_ids.is_empty() {
        let lock_items: Vec<(&str, i64)> = lockable_page_ids
            .iter()
            .map(|&id| ("WikiPage", id))
            .collect();
        wf.module_locks =
            crate::module_lock::load_module_locks(pool, &lock_items, &scope.users).await?;
    }

    facts.wiki = wf;
    Ok(facts)
}
