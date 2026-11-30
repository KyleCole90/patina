//! Row types, loader, and shared policy helpers for `Folder` and `Attachment`
//! (`app/models/folder.rb`, `app/models/attachment.rb`).

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};
use yaml_rust2::{Yaml, YamlLoader};

use crate::Policy;
use crate::coursework_facts::{self, CourseworkScope};
use crate::enrollment_facts::{GroupScope, load_groups};
use crate::facts::{Course, CourseState, Facts};
use crate::ids::{AccountId, CourseId, UserId};
use crate::rules::Model;

/// `Course::TAB_FILES`
const TAB_FILES_ID: i64 = 11;

/// Scope for loading `FilesFacts` alongside base `Facts` and `GroupFacts`.
#[derive(Clone, Debug, Default)]
pub struct FilesScope {
    pub users: Vec<UserId>,
    pub accounts: Vec<AccountId>,
    pub courses: Vec<CourseId>,
    pub groups: Vec<i64>,
    pub folders: Vec<i64>,
    pub attachments: Vec<i64>,
}

/// Rows needed by `Folder` and `Attachment` policy rules, attached to `Facts`
/// as `facts.files`.
#[derive(Clone, Debug, Default)]
pub struct FilesFacts {
    pub folders: HashMap<i64, Folder>,
    pub attachments: HashMap<i64, Attachment>,
    /// `course_id` -> whether `Course::TAB_FILES` (id 11) is hidden in `tab_configuration`.
    pub course_files_tab_hidden: HashMap<CourseId, bool>,
    /// `attachment_id`s that have at least one `attachment_associations` row
    /// with `context_type = 'Submission'`.
    pub submission_associated_attachments: HashSet<i64>,
    /// `(attachment_id, submission_user_id)` from `attachment_associations`
    /// joined to `submissions` (`context_type = 'Submission'`).
    pub attachment_submission_users: HashSet<(i64, UserId)>,
    /// `attachment_id` -> active `context_module` lock info for `could_be_locked` items.
    pub attachment_module_tags: HashMap<i64, Vec<ModuleTagInfo>>,
    /// `attachment_id` -> whether any active submission on its assignment references it
    /// (for `Attachment#can_read_through_assignment?`).
    pub assignment_submission_attachments: HashMap<(i64, UserId), bool>,
    /// Module tag id -> `ContentTag#locked_for?(user)` from the user's progression, for
    /// tags gated by prerequisites or sequential progress. The caller fills it in.
    pub gated_tag_locks: HashMap<i64, bool>,
}

/// Polymorphic context of a `Folder` or `Attachment`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileContext {
    Course(CourseId),
    Group(i64),
    User(UserId),
    Account(AccountId),
    Assignment(i64),
    Submission(i64),
    Other,
}

impl FileContext {
    pub fn parse(context_type: Option<&str>, context_id: Option<i64>) -> FileContext {
        match (context_type, context_id) {
            (Some("Course"), Some(id)) => FileContext::Course(CourseId(id)),
            (Some("Group"), Some(id)) => FileContext::Group(id),
            (Some("User"), Some(id)) => FileContext::User(UserId(id)),
            (Some("Account"), Some(id)) => FileContext::Account(AccountId(id)),
            (Some("Assignment"), Some(id)) => FileContext::Assignment(id),
            (Some("Submission"), Some(id)) => FileContext::Submission(id),
            _ => FileContext::Other,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Folder {
    pub id: i64,
    pub context: FileContext,
    pub parent_folder_id: Option<i64>,
    pub workflow_state: String,
    pub locked: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub submission_context_code: Option<String>,
}

impl Folder {
    /// `Folder#for_submissions?`
    pub fn for_submissions(&self) -> bool {
        self.submission_context_code.is_some()
    }

    /// `Folder#currently_locked?`
    pub fn currently_locked(&self, now: NaiveDateTime) -> bool {
        self.locked
            || self.lock_at.is_some_and(|t| now > t)
            || self.unlock_at.is_some_and(|t| now < t)
            || self.workflow_state == "hidden"
    }
}

#[derive(Clone, Debug)]
pub struct Attachment {
    pub id: i64,
    pub context: FileContext,
    pub folder_id: Option<i64>,
    pub user_id: Option<UserId>,
    pub file_state: String,
    pub locked: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub could_be_locked: bool,
    pub visibility_level: String,
}

impl Attachment {
    /// `Attachment#public?`
    pub fn is_public(&self) -> bool {
        self.file_state == "public"
    }

    /// `Attachment#supports_visibility?` — only `Course` responds to `files_visibility_option`.
    pub fn supports_visibility(&self) -> bool {
        matches!(self.context, FileContext::Course(_))
    }
}

/// Minimal `context_module` lock details for an attachment's `content_tags`.
#[derive(Clone, Debug)]
pub struct ModuleTagInfo {
    pub tag_id: i64,
    pub position: Option<i32>,
    pub module_id: i64,
    pub course_id: CourseId,
    pub module_name: Option<String>,
    pub module_workflow_state: String,
    pub module_unlock_at: Option<NaiveDateTime>,
    pub has_prerequisites: bool,
    pub require_sequential_progress: bool,
    pub has_completion_requirements: bool,
}

/// Structured result of `Attachment#locked_for?(user, check_policies:)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachmentLock {
    ManuallyLocked,
    UnlockAt(NaiveDateTime),
    LockAt(NaiveDateTime),
    /// Locked by an unpublished or future-`unlock_at` context module.
    ContextModule {
        id: i64,
        name: Option<String>,
        context_type: &'static str,
        context_id: i64,
        workflow_state: String,
        unlock_at: Option<NaiveDateTime>,
        /// True when prerequisites or sequential progress require full progression checks.
        complex: bool,
    },
}

#[derive(FromRow)]
struct FolderRow {
    id: i64,
    context_type: String,
    context_id: i64,
    parent_folder_id: Option<i64>,
    workflow_state: String,
    locked: Option<bool>,
    lock_at: Option<NaiveDateTime>,
    unlock_at: Option<NaiveDateTime>,
    submission_context_code: Option<String>,
}

#[derive(FromRow)]
struct AttachmentRow {
    id: i64,
    context_type: Option<String>,
    context_id: Option<i64>,
    folder_id: Option<i64>,
    user_id: Option<i64>,
    file_state: Option<String>,
    locked: Option<bool>,
    lock_at: Option<NaiveDateTime>,
    unlock_at: Option<NaiveDateTime>,
    could_be_locked: Option<bool>,
    visibility_level: String,
}

#[derive(FromRow)]
struct ModuleTagRow {
    attachment_id: i64,
    tag_id: i64,
    position: Option<i32>,
    module_id: i64,
    context_id: i64,
    name: Option<String>,
    workflow_state: String,
    unlock_at: Option<NaiveDateTime>,
    prerequisites: Option<String>,
    require_sequential_progress: Option<bool>,
    completion_requirements: Option<String>,
}

fn uniq_i64(iter: impl IntoIterator<Item = i64>) -> Vec<i64> {
    iter.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

/// Loads base `Facts`, `GroupFacts`, any needed `CourseworkFacts`, and `FilesFacts`
/// for every `Folder`, `Attachment`, and context reachable from `scope`.
pub async fn load_files(pool: &PgPool, scope: &FilesScope) -> Result<Facts, sqlx::Error> {
    let mut ff = FilesFacts::default();
    let mut folder_ids: BTreeSet<i64> = scope.folders.iter().copied().collect();
    let mut course_ids: BTreeSet<i64> = scope.courses.iter().map(|c| c.0).collect();
    let mut group_ids: BTreeSet<i64> = scope.groups.iter().copied().collect();
    let mut user_ids: BTreeSet<i64> = scope.users.iter().map(|u| u.0).collect();
    let mut account_ids: BTreeSet<i64> = scope.accounts.iter().map(|a| a.0).collect();
    let mut assignment_ids: BTreeSet<i64> = BTreeSet::new();
    let mut submission_ids: BTreeSet<i64> = BTreeSet::new();

    // 1. Load requested attachments.
    let att_ids = uniq_i64(scope.attachments.iter().copied());
    let mut could_be_locked_ids = Vec::new();
    if !att_ids.is_empty() {
        let rows: Vec<AttachmentRow> = sqlx::query_as(
            "SELECT id, context_type, context_id, folder_id, user_id, file_state,
                    locked, lock_at, unlock_at, could_be_locked, visibility_level
             FROM public.attachments
             WHERE id = ANY($1)",
        )
        .bind(&att_ids)
        .fetch_all(pool)
        .await?;

        for r in rows {
            let ctx = FileContext::parse(r.context_type.as_deref(), r.context_id);
            match ctx {
                FileContext::Course(c) => {
                    course_ids.insert(c.0);
                }
                FileContext::Group(g) => {
                    group_ids.insert(g);
                }
                FileContext::User(u) => {
                    user_ids.insert(u.0);
                }
                FileContext::Account(a) => {
                    account_ids.insert(a.0);
                }
                FileContext::Assignment(a) => {
                    assignment_ids.insert(a);
                }
                FileContext::Submission(s) => {
                    submission_ids.insert(s);
                }
                FileContext::Other => {}
            }
            if let Some(fid) = r.folder_id {
                folder_ids.insert(fid);
            }
            if let Some(uid) = r.user_id {
                user_ids.insert(uid);
            }
            if r.could_be_locked.unwrap_or(false) {
                could_be_locked_ids.push(r.id);
            }
            ff.attachments.insert(
                r.id,
                Attachment {
                    id: r.id,
                    context: ctx,
                    folder_id: r.folder_id,
                    user_id: r.user_id.map(UserId),
                    file_state: r.file_state.unwrap_or_default(),
                    locked: r.locked.unwrap_or(false),
                    lock_at: r.lock_at,
                    unlock_at: r.unlock_at,
                    could_be_locked: r.could_be_locked.unwrap_or(false),
                    visibility_level: r.visibility_level,
                },
            );
        }

        // Attachment associations with submissions (`associated_with_submission?` and submission user rule).
        let assoc_rows: Vec<(i64, Option<i64>)> = sqlx::query_as(
            "SELECT aa.attachment_id, s.user_id
             FROM public.attachment_associations aa
             LEFT JOIN public.submissions s ON s.id = aa.context_id
             WHERE aa.attachment_id = ANY($1) AND aa.context_type = 'Submission'",
        )
        .bind(&att_ids)
        .fetch_all(pool)
        .await?;
        for (aid, sub_user) in assoc_rows {
            ff.submission_associated_attachments.insert(aid);
            if let Some(uid) = sub_user {
                ff.attachment_submission_users.insert((aid, UserId(uid)));
            }
        }
    }

    // 2. Load requested folders AND their full ancestor chain so parent_folder is always present.
    let seed_folders: Vec<i64> = folder_ids.iter().copied().collect();
    if !seed_folders.is_empty() {
        let rows: Vec<FolderRow> = sqlx::query_as(
            "WITH RECURSIVE chain AS (
                SELECT id, context_type, context_id, parent_folder_id, workflow_state,
                       locked, lock_at, unlock_at, submission_context_code
                FROM public.folders
                WHERE id = ANY($1)
                UNION
                SELECT f.id, f.context_type, f.context_id, f.parent_folder_id, f.workflow_state,
                       f.locked, f.lock_at, f.unlock_at, f.submission_context_code
                FROM public.folders f
                JOIN chain c ON c.parent_folder_id = f.id
             )
             SELECT id, context_type, context_id, parent_folder_id, workflow_state,
                    locked, lock_at, unlock_at, submission_context_code
             FROM chain",
        )
        .bind(&seed_folders)
        .fetch_all(pool)
        .await?;
        for r in rows {
            let ctx = FileContext::parse(Some(r.context_type.as_str()), Some(r.context_id));
            match ctx {
                FileContext::Course(c) => {
                    course_ids.insert(c.0);
                }
                FileContext::Group(g) => {
                    group_ids.insert(g);
                }
                FileContext::User(u) => {
                    user_ids.insert(u.0);
                }
                FileContext::Account(a) => {
                    account_ids.insert(a.0);
                }
                _ => {}
            }
            ff.folders.insert(
                r.id,
                Folder {
                    id: r.id,
                    context: ctx,
                    parent_folder_id: r.parent_folder_id,
                    workflow_state: r.workflow_state,
                    locked: r.locked.unwrap_or(false),
                    lock_at: r.lock_at,
                    unlock_at: r.unlock_at,
                    submission_context_code: r.submission_context_code,
                },
            );
        }
    }

    // 3. Context module tags for `could_be_locked` attachments.
    if !could_be_locked_ids.is_empty() {
        let rows: Vec<ModuleTagRow> = sqlx::query_as(
            "SELECT t.content_id AS attachment_id, t.id AS tag_id, t.position, m.id AS module_id, m.context_id,
                    m.name, m.workflow_state, m.unlock_at, m.prerequisites,
                    m.require_sequential_progress, m.completion_requirements
             FROM public.content_tags t
             JOIN public.context_modules m ON m.id = t.context_module_id
             WHERE t.content_type = 'Attachment'
               AND t.content_id = ANY($1)
               AND t.tag_type = 'context_module'
               AND t.workflow_state <> 'deleted'
               AND m.workflow_state <> 'deleted'
             ORDER BY t.id",
        )
        .bind(&could_be_locked_ids)
        .fetch_all(pool)
        .await?;
        for r in rows {
            course_ids.insert(r.context_id);
            let has_prereqs = yaml_nonempty_seq(r.prerequisites.as_deref());
            let has_reqs = yaml_nonempty_seq(r.completion_requirements.as_deref());
            ff.attachment_module_tags
                .entry(r.attachment_id)
                .or_default()
                .push(ModuleTagInfo {
                    tag_id: r.tag_id,
                    position: r.position,
                    module_id: r.module_id,
                    course_id: CourseId(r.context_id),
                    module_name: r.name,
                    module_workflow_state: r.workflow_state,
                    module_unlock_at: r.unlock_at,
                    has_prerequisites: has_prereqs,
                    require_sequential_progress: r.require_sequential_progress.unwrap_or(false),
                    has_completion_requirements: has_reqs,
                });
        }
    }

    // 4. Discover courses from any Assignment/Submission contexts.
    if !assignment_ids.is_empty() {
        let a_vec: Vec<i64> = assignment_ids.iter().copied().collect();
        let a_courses: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT context_id FROM public.assignments WHERE id = ANY($1)",
        )
        .bind(&a_vec)
        .fetch_all(pool)
        .await?;
        course_ids.extend(a_courses);
    }
    if !submission_ids.is_empty() {
        let s_vec: Vec<i64> = submission_ids.iter().copied().collect();
        let s_rows: Vec<(i64, Option<i64>, i64)> = sqlx::query_as(
            "SELECT assignment_id, course_id, user_id FROM public.submissions WHERE id = ANY($1)",
        )
        .bind(&s_vec)
        .fetch_all(pool)
        .await?;
        for (aid, cid, uid) in s_rows {
            assignment_ids.insert(aid);
            if let Some(c) = cid {
                course_ids.insert(c);
            }
            user_ids.insert(uid);
        }
    }

    // 5. Load `courses.tab_configuration` to know if `TAB_FILES` (11) is hidden.
    let course_vec: Vec<i64> = course_ids.iter().copied().collect();
    if !course_vec.is_empty() {
        let tab_rows: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, tab_configuration FROM public.courses WHERE id = ANY($1)",
        )
        .bind(&course_vec)
        .fetch_all(pool)
        .await?;
        for (cid, cfg) in tab_rows {
            ff.course_files_tab_hidden
                .insert(CourseId(cid), tab_hidden(cfg.as_deref(), TAB_FILES_ID));
        }
    }

    // 6. Load base Facts + GroupFacts.
    let gscope = GroupScope {
        users: user_ids.into_iter().map(UserId).collect(),
        accounts: account_ids.into_iter().map(AccountId).collect(),
        courses: course_ids.into_iter().map(CourseId).collect(),
        groups: group_ids.into_iter().collect(),
        ..GroupScope::default()
    };
    let mut facts = load_groups(pool, &gscope).await?;

    // 7. Load CourseworkFacts if any Attachment belongs to an Assignment or Submission.
    if !assignment_ids.is_empty() || !submission_ids.is_empty() {
        let cw_scope = CourseworkScope {
            assignments: assignment_ids.into_iter().collect(),
            submissions: submission_ids.into_iter().collect(),
            ..CourseworkScope::default()
        };
        coursework_facts::load(pool, &mut facts, &cw_scope).await?;
    }

    facts.files = ff;
    Ok(facts)
}

/// Parses `courses.tab_configuration` YAML and returns whether tab `tab_id` has `hidden: true`.
fn tab_hidden(text: Option<&str>, tab_id: i64) -> bool {
    let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
        return false;
    };
    let Ok(docs) = YamlLoader::load_from_str(text) else {
        return false;
    };
    let Some(Yaml::Array(items)) = docs.into_iter().next() else {
        return false;
    };
    for item in items {
        let Yaml::Hash(h) = item else { continue };
        let id = h
            .get(&Yaml::String(":id".into()))
            .or_else(|| h.get(&Yaml::String("id".into())));
        if id == Some(&Yaml::Integer(tab_id)) {
            let hidden = h
                .get(&Yaml::String(":hidden".into()))
                .or_else(|| h.get(&Yaml::String("hidden".into())));
            return !matches!(hidden, None | Some(Yaml::Null) | Some(Yaml::Boolean(false)));
        }
    }
    false
}

fn yaml_nonempty_seq(text: Option<&str>) -> bool {
    let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
        return false;
    };
    let Ok(docs) = YamlLoader::load_from_str(text) else {
        return false;
    };
    matches!(docs.into_iter().next(), Some(Yaml::Array(a)) if !a.is_empty())
}

impl Policy<'_> {
    /// Safe `context.grants_right?(user, right)` across all `FileContext` kinds.
    /// Returns `false` if the context model does not define `right` (matching Ruby).
    pub fn file_context_grants(
        &self,
        ctx: FileContext,
        user: Option<UserId>,
        right: &str,
    ) -> bool {
        match ctx {
            FileContext::Course(cid) => {
                Course::right(right).is_some()
                    && self
                        .facts
                        .courses
                        .get(&cid)
                        .is_some_and(|c| self.grants(c, user, right))
            }
            FileContext::Group(gid) => {
                crate::enrollment_facts::Group::right(right).is_some()
                    && self
                        .facts
                        .group_facts
                        .groups
                        .get(&gid)
                        .is_some_and(|g| self.grants(g, user, right))
            }
            FileContext::User(uid) => {
                crate::facts::User::right(right).is_some()
                    && self
                        .facts
                        .users
                        .get(&uid)
                        .is_some_and(|u| self.grants(u, user, right))
            }
            FileContext::Account(aid) => {
                crate::facts::Account::right(right).is_some()
                    && self
                        .facts
                        .accounts
                        .get(&aid)
                        .is_some_and(|a| self.grants(a, user, right))
            }
            FileContext::Assignment(aid) => {
                coursework_facts::Assignment::right(right).is_some()
                    && self
                        .facts
                        .coursework
                        .assignments
                        .get(&aid)
                        .is_some_and(|a| self.grants(a, user, right))
            }
            FileContext::Submission(sid) => {
                coursework_facts::Submission::right(right).is_some()
                    && self
                        .facts
                        .coursework
                        .submissions
                        .get(&sid)
                        .is_some_and(|s| self.grants(s, user, right))
            }
            FileContext::Other => false,
        }
    }

    pub fn file_context_grants_any(
        &self,
        ctx: FileContext,
        user: Option<UserId>,
        rights: &[&str],
    ) -> bool {
        rights
            .iter()
            .any(|r| self.file_context_grants(ctx, user, r))
    }

    /// `Course#files_visibility_option` (mirrors `Course#files_visibility` in `course.rs`).
    pub(crate) fn course_files_visibility(&self, c: &Course) -> String {
        if let Some(v) = c.settings.word("files_visibility") {
            return v.to_string();
        }
        if let Some(v) = c.settings.word("overridden_course_visibility") {
            return v.to_string();
        }
        if c.is_public {
            "public".into()
        } else if c.settings.truthy("is_public_to_auth_users") {
            "institution".into()
        } else {
            "course".into()
        }
    }

    /// `Course#unenrolled_user_can_read?(user, setting)`
    pub(crate) fn course_unenrolled_can_read(
        &self,
        c: &Course,
        user: Option<UserId>,
        setting: &str,
    ) -> bool {
        c.state == CourseState::Available
            && (setting == "public" || (setting == "institution" && user.is_some()))
    }
}
