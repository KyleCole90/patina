//! Row types, loader, and shared policy helpers for Assignment, Submission,
//! DiscussionTopic, and DiscussionEntry.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

use crate::account::perm;
use crate::facts::{Course, DateState, EnrollmentType, Facts, Settings};
use crate::ids::{AccountId, CourseId, UserId};
use crate::registry::PermissionDef;
use crate::{PermContext, Policy};

/// Additional scope for loading coursework policy facts into `Facts`.
#[derive(Clone, Debug, Default)]
pub struct CourseworkScope {
    pub assignments: Vec<i64>,
    pub submissions: Vec<i64>,
    pub discussion_topics: Vec<i64>,
    pub discussion_entries: Vec<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct CourseworkFacts {
    pub assignments: HashMap<i64, Assignment>,
    pub submissions: HashMap<i64, Submission>,
    pub discussion_topics: HashMap<i64, DiscussionTopic>,
    pub discussion_entries: HashMap<i64, DiscussionEntry>,
    pub groups: HashMap<i64, Group>,
    pub group_memberships: Vec<GroupMembership>,
    pub group_categories: HashMap<i64, GroupCategory>,
    pub overrides: Vec<AssignmentOverride>,
    pub override_students: Vec<AssignmentOverrideStudent>,
    pub grading_periods: HashMap<i64, GradingPeriod>,
    pub courses_with_grading_periods: HashSet<CourseId>,
    pub post_policies: Vec<PostPolicy>,
    /// `(submission_id, assessor_id)` from `assessment_requests` where `asset_type = 'Submission'`.
    pub assessment_requests: Vec<(i64, UserId)>,
    /// `discussion_topic_id` -> active `course_section_id`s from `discussion_topic_section_visibilities`.
    pub topic_section_visibilities: HashMap<i64, Vec<i64>>,
    /// `discussion_topic_id`s that have at least one active (non-deleted) discussion entry.
    pub topic_has_active_entries: HashSet<i64>,
    /// `course_id` -> active `course_section_id`s.
    pub active_course_sections: HashMap<CourseId, Vec<i64>>,
    /// Enrollment rows with section/limit/temporary fields for loaded courses & users.
    pub cw_enrollments: Vec<CwEnrollment>,
    /// `assignment_id`s that have a non-vericite `assignment_configuration_tool_lookups` row.
    pub non_vericite_tool_lookups: HashSet<i64>,
    /// `assignment_id` -> non-deleted `context_module_id`s.
    pub assignment_modules: HashMap<i64, Vec<i64>>,
    /// `discussion_topic_id` -> non-deleted `context_module_id`s.
    pub topic_modules: HashMap<i64, Vec<i64>>,
    /// Module membership for the quiz or ungraded page whose availability is being checked.
    pub item_modules: HashMap<AvailabilityItem, Vec<i64>>,
    /// `assignment_id` -> `discussion_topic_id` for active discussion topics linked to assignments.
    pub topic_by_assignment: HashMap<i64, i64>,
    /// Active submission rows indexed by `(assignment_id, user_id)` for fast lookup.
    pub submissions_by_assignment_user: HashMap<(i64, UserId), SubmissionSummary>,
    /// Active submission summaries by `assignment_id` (for `in_closed_grading_period?`).
    pub active_submissions_by_assignment: HashMap<i64, Vec<(UserId, Option<i64>)>>,
}

#[derive(Clone, Debug)]
pub struct Assignment {
    pub id: i64,
    pub course_id: CourseId,
    pub workflow_state: String,
    pub submission_types: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub could_be_locked: bool,
    pub only_visible_to_overrides: bool,
    pub group_category_id: Option<i64>,
    pub moderated_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub final_grader_id: Option<UserId>,
    pub peer_reviews: bool,
    pub peer_review_submission_required: bool,
    pub turnitin_settings: Settings,
}

impl Assignment {
    pub fn published(&self) -> bool {
        self.workflow_state == "published"
    }

    pub fn unpublished(&self) -> bool {
        self.workflow_state == "unpublished"
    }

    pub fn submittable_type(&self) -> bool {
        match self.submission_types.as_deref() {
            Some(s) => !matches!(
                s,
                "" | "none"
                    | "not_graded"
                    | "online_quiz"
                    | "discussion_topic"
                    | "wiki_page"
                    | "attendance"
            ),
            None => false,
        }
    }

    pub fn non_digital_submission(&self) -> bool {
        matches!(
            self.submission_types.as_deref().unwrap_or("").trim(),
            "on_paper" | "none" | "not_graded" | ""
        )
    }

    pub fn grades_published(&self) -> bool {
        !self.moderated_grading || self.grades_published_at.is_some()
    }
}

#[derive(Clone, Debug)]
pub struct SubmissionSummary {
    pub excused: bool,
    pub has_submission: bool,
}

#[derive(Clone, Debug)]
pub struct Submission {
    pub id: i64,
    pub assignment_id: i64,
    pub course_id: CourseId,
    pub user_id: UserId,
    pub workflow_state: String,
    pub submission_type: Option<String>,
    pub score: Option<f64>,
    pub submitted_at: Option<NaiveDateTime>,
    pub graded_at: Option<NaiveDateTime>,
    pub posted_at: Option<NaiveDateTime>,
    pub excused: bool,
    pub grade_matches_current_submission: Option<bool>,
    pub grader_id: Option<UserId>,
    pub grading_period_id: Option<i64>,
    pub turnitin_data: Settings,
}

impl Submission {
    pub fn deleted(&self) -> bool {
        self.workflow_state == "deleted"
    }

    pub fn posted(&self) -> bool {
        self.posted_at.is_some()
    }

    pub fn graded(&self) -> bool {
        self.excused || (self.score.is_some() && self.workflow_state == "graded")
    }

    pub fn needs_grading(&self) -> bool {
        self.submission_type.is_some()
            && (self.workflow_state == "pending_review"
                || ((self.workflow_state == "submitted" || self.workflow_state == "graded")
                    && (self.score.is_none()
                        || !self.grade_matches_current_submission.unwrap_or(false))))
    }

    pub fn resubmitted(&self) -> bool {
        self.needs_grading() && self.grade_matches_current_submission == Some(false)
    }

    pub fn current_submission_graded(&self) -> bool {
        self.graded()
            && match self.submitted_at {
                None => true,
                Some(sub_at) => self.graded_at.is_some_and(|g| g >= sub_at),
            }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopicContext {
    Course(CourseId),
    Group(i64),
    Other,
}

#[derive(Clone, Debug)]
pub struct DiscussionTopic {
    pub id: i64,
    pub context: TopicContext,
    pub is_announcement: bool,
    pub user_id: Option<UserId>,
    pub workflow_state: String,
    pub delayed_post_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub locked: bool,
    pub could_be_locked: bool,
    pub assignment_id: Option<i64>,
    pub root_topic_id: Option<i64>,
    pub group_category_id: Option<i64>,
    pub allow_rating: bool,
    pub only_graders_can_rate: bool,
    pub is_section_specific: bool,
    pub only_visible_to_overrides: bool,
    /// `discussion_type == "threaded"` or `has_threaded_replies?`, the
    /// parts of `threaded?` that need no context.
    pub threaded_or_has_replies: bool,
    /// `checkpoints?`: the topic's assignment has sub assignments.
    pub has_checkpoints: bool,
}

impl DiscussionTopic {
    pub fn published(&self) -> bool {
        if self.is_announcement {
            return true;
        }
        self.workflow_state != "unpublished"
    }
}

#[derive(Clone, Debug)]
pub struct DiscussionEntry {
    pub id: i64,
    pub discussion_topic_id: i64,
    pub user_id: Option<UserId>,
    pub workflow_state: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupContext {
    Course(CourseId),
    Account(AccountId),
    Other,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub id: i64,
    pub context: GroupContext,
    pub workflow_state: String,
    pub group_category_id: Option<i64>,
    pub leader_id: Option<UserId>,
    pub non_collaborative: bool,
    pub join_level: Option<String>,
}

impl Group {
    pub fn deleted(&self) -> bool {
        self.workflow_state == "deleted"
    }
}

#[derive(Clone, Debug)]
pub struct GroupCategory {
    pub id: i64,
    pub role: Option<String>,
    pub non_collaborative: bool,
}

impl GroupCategory {
    pub fn communities(&self) -> bool {
        self.role.as_deref() == Some("communities")
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GroupMembership {
    pub group_id: i64,
    pub user_id: UserId,
    pub moderator: bool,
}

#[derive(Clone, Debug)]
pub struct AssignmentOverride {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
    pub quiz_id: Option<i64>,
    pub wiki_page_id: Option<i64>,
    pub context_module_id: Option<i64>,
    pub set_type: String,
    pub set_id: Option<i64>,
    pub due_at_overridden: bool,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at_overridden: bool,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at_overridden: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub unassign_item: bool,
}

impl AssignmentOverride {
    pub fn adhoc(&self) -> bool {
        self.set_type == "ADHOC"
    }

    pub fn availability_expired(&self, now: NaiveDateTime) -> bool {
        if self.adhoc() {
            return false;
        }
        self.lock_at_overridden && self.lock_at.is_some_and(|t| t <= now)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AssignmentOverrideStudent {
    pub assignment_override_id: i64,
    pub assignment_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
    pub context_module_id: Option<i64>,
    pub user_id: UserId,
}

#[derive(Clone, Copy, Debug)]
pub struct GradingPeriod {
    pub id: i64,
    pub workflow_state_active: bool,
    pub close_date: Option<NaiveDateTime>,
    pub end_date: NaiveDateTime,
}

impl GradingPeriod {
    pub fn closed(&self, now: NaiveDateTime) -> bool {
        let close = self.close_date.unwrap_or(self.end_date);
        now > close
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PostPolicy {
    pub course_id: Option<CourseId>,
    pub assignment_id: Option<i64>,
    pub post_manually: bool,
}

#[derive(Clone, Debug)]
pub struct CwEnrollment {
    pub user_id: UserId,
    pub course_id: CourseId,
    pub course_section_id: i64,
    pub kind: EnrollmentType,
    pub workflow_state: String,
    pub date_state: DateState,
    pub associated_user_id: Option<UserId>,
    pub limit_privileges_to_course_section: bool,
    pub is_temporary: bool,
}

impl CwEnrollment {
    pub fn active_by_date(&self) -> bool {
        self.date_state == DateState::Active
    }
}

fn dedup_i64(v: impl IntoIterator<Item = i64>) -> Vec<i64> {
    v.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

#[derive(FromRow)]
struct AssignmentRow {
    id: i64,
    context_id: i64,
    workflow_state: String,
    submission_types: Option<String>,
    due_at: Option<NaiveDateTime>,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    could_be_locked: Option<bool>,
    only_visible_to_overrides: bool,
    group_category_id: Option<i64>,
    moderated_grading: bool,
    grades_published_at: Option<NaiveDateTime>,
    final_grader_id: Option<i64>,
    peer_reviews: Option<bool>,
    peer_review_submission_required: Option<bool>,
    turnitin_settings: Option<String>,
}

#[derive(FromRow)]
struct SubmissionRow {
    id: i64,
    assignment_id: i64,
    course_id: Option<i64>,
    user_id: i64,
    workflow_state: String,
    submission_type: Option<String>,
    score: Option<f64>,
    submitted_at: Option<NaiveDateTime>,
    graded_at: Option<NaiveDateTime>,
    posted_at: Option<NaiveDateTime>,
    excused: Option<bool>,
    grade_matches_current_submission: Option<bool>,
    grader_id: Option<i64>,
    grading_period_id: Option<i64>,
    turnitin_data: Option<String>,
}

#[derive(FromRow)]
struct DiscussionTopicRow {
    id: i64,
    context_id: i64,
    context_type: String,
    #[sqlx(rename = "type")]
    kind: Option<String>,
    user_id: Option<i64>,
    workflow_state: String,
    delayed_post_at: Option<NaiveDateTime>,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    locked: Option<bool>,
    could_be_locked: Option<bool>,
    assignment_id: Option<i64>,
    root_topic_id: Option<i64>,
    group_category_id: Option<i64>,
    allow_rating: Option<bool>,
    only_graders_can_rate: Option<bool>,
    is_section_specific: Option<bool>,
    only_visible_to_overrides: bool,
    threaded_or_has_replies: bool,
    has_checkpoints: bool,
}

#[derive(FromRow)]
struct OverrideRow {
    id: i64,
    assignment_id: Option<i64>,
    discussion_topic_id: Option<i64>,
    quiz_id: Option<i64>,
    wiki_page_id: Option<i64>,
    context_module_id: Option<i64>,
    set_type: Option<String>,
    set_id: Option<i64>,
    due_at_overridden: bool,
    due_at: Option<NaiveDateTime>,
    unlock_at_overridden: bool,
    unlock_at: Option<NaiveDateTime>,
    lock_at_overridden: bool,
    lock_at: Option<NaiveDateTime>,
    unassign_item: bool,
}

#[derive(FromRow)]
struct CwEnrollmentRow {
    user_id: i64,
    course_id: i64,
    course_section_id: i64,
    #[sqlx(rename = "type")]
    kind: String,
    workflow_state: String,
    state: Option<String>,
    associated_user_id: Option<i64>,
    limit_privileges_to_course_section: Option<bool>,
    temporary_enrollment_source_user_id: Option<i64>,
}

/// Loads coursework rows (Assignment, Submission, DiscussionTopic, DiscussionEntry,
/// plus overrides, groups, grading periods, post policies, and section enrollments)
/// into `facts.coursework`.
pub async fn load(
    pool: &PgPool,
    facts: &mut Facts,
    scope: &CourseworkScope,
) -> Result<(), sqlx::Error> {
    load_with_item(pool, facts, scope, None, None).await
}

/// Quizzes and ungraded pages have their own override foreign keys.
/// Graded pages use their assignment for lock checks.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AvailabilityItem {
    Quiz(i64),
    WikiPage(i64),
}

/// Load the same overrides, memberships and section visibility used for assignments.
pub async fn load_availability(pool: &PgPool, facts: &mut Facts, item: AvailabilityItem) -> Result<(), sqlx::Error> {
    load_with_item(pool, facts, &CourseworkScope::default(), Some(item), None).await
}

/// A draft discussion has no id for the topic loader. Account groups
/// also have no parent course from which to discover the group.
pub async fn load_topic_draft(
    pool: &PgPool,
    facts: &mut Facts,
    group: Option<i64>,
) -> Result<(), sqlx::Error> {
    load_with_item(pool, facts, &CourseworkScope::default(), None, group).await
}

async fn load_with_item(
    pool: &PgPool,
    facts: &mut Facts,
    scope: &CourseworkScope,
    item: Option<AvailabilityItem>,
    draft_group: Option<i64>,
) -> Result<(), sqlx::Error> {
    let cw = &mut facts.coursework;

    // 1. DiscussionEntries requested
    let entry_ids = dedup_i64(scope.discussion_entries.iter().copied());
    let mut topic_ids: BTreeSet<i64> = scope.discussion_topics.iter().copied().collect();
    if !entry_ids.is_empty() {
        let rows: Vec<(i64, Option<i64>, Option<i64>, Option<String>)> = sqlx::query_as(
            "SELECT id, discussion_topic_id, user_id, workflow_state
             FROM public.discussion_entries WHERE id = ANY($1)",
        )
        .bind(&entry_ids)
        .fetch_all(pool)
        .await?;
        for (id, dt_id, user_id, ws) in rows {
            if let Some(dt_id) = dt_id {
                topic_ids.insert(dt_id);
                cw.discussion_entries.insert(
                    id,
                    DiscussionEntry {
                        id,
                        discussion_topic_id: dt_id,
                        user_id: user_id.map(UserId),
                        workflow_state: ws.unwrap_or_default(),
                    },
                );
            }
        }
    }

    // 2. Submissions requested
    let sub_ids = dedup_i64(scope.submissions.iter().copied());
    let mut assignment_ids: BTreeSet<i64> = scope.assignments.iter().copied().collect();
    if !sub_ids.is_empty() {
        let rows: Vec<SubmissionRow> = sqlx::query_as(
            "SELECT id, assignment_id, course_id, user_id, workflow_state, submission_type, score,
                    submitted_at, graded_at, posted_at, excused, grade_matches_current_submission,
                    grader_id, grading_period_id, turnitin_data
             FROM public.submissions WHERE id = ANY($1)",
        )
        .bind(&sub_ids)
        .fetch_all(pool)
        .await?;
        for r in rows {
            assignment_ids.insert(r.assignment_id);
            cw.submissions.insert(
                r.id,
                Submission {
                    id: r.id,
                    assignment_id: r.assignment_id,
                    course_id: CourseId(r.course_id.unwrap_or(0)),
                    user_id: UserId(r.user_id),
                    workflow_state: r.workflow_state,
                    submission_type: r.submission_type,
                    score: r.score,
                    submitted_at: r.submitted_at,
                    graded_at: r.graded_at,
                    posted_at: r.posted_at,
                    excused: r.excused.unwrap_or(false),
                    grade_matches_current_submission: r.grade_matches_current_submission,
                    grader_id: r.grader_id.map(UserId),
                    grading_period_id: r.grading_period_id,
                    turnitin_data: Settings::parse(r.turnitin_data.as_deref()),
                },
            );
        }
    }

    // 3. DiscussionTopics (including any root_topic_id closure and topics linked to assignments)
    if !assignment_ids.is_empty() {
        let a_vec: Vec<i64> = assignment_ids.iter().copied().collect();
        let linked: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT id, assignment_id FROM public.discussion_topics
             WHERE assignment_id = ANY($1) AND workflow_state <> 'deleted'",
        )
        .bind(&a_vec)
        .fetch_all(pool)
        .await?;
        for (dt_id, a_id) in linked {
            topic_ids.insert(dt_id);
            cw.topic_by_assignment.entry(a_id).or_insert(dt_id);
        }
    }

    // Load discussion_topics plus their root_topics
    let mut pending_topics: Vec<i64> = topic_ids.iter().copied().collect();
    while !pending_topics.is_empty() {
        let rows: Vec<DiscussionTopicRow> = sqlx::query_as(
            "SELECT id, context_id, context_type, type, user_id, workflow_state,
                    delayed_post_at, unlock_at, lock_at, locked, could_be_locked,
                    assignment_id, root_topic_id, group_category_id, allow_rating,
                    only_graders_can_rate, is_section_specific, only_visible_to_overrides,
                    (COALESCE(discussion_type, 'not_threaded') = 'threaded' OR EXISTS (
                       SELECT 1 FROM public.discussion_entries de
                       WHERE de.parent_id IS NOT NULL AND de.workflow_state <> 'deleted'
                         AND (de.discussion_topic_id = t.id OR de.discussion_topic_id IN (
                           SELECT c.id FROM public.discussion_topics c WHERE c.root_topic_id = t.id))
                    )) AS threaded_or_has_replies,
                    (t.assignment_id IS NOT NULL AND EXISTS (
                       SELECT 1 FROM public.assignments sa
                       WHERE sa.parent_assignment_id = t.assignment_id AND sa.workflow_state <> 'deleted'
                         AND sa.type = 'SubAssignment'
                    )) AS has_checkpoints
             FROM public.discussion_topics t WHERE id = ANY($1)",
        )
        .bind(&pending_topics)
        .fetch_all(pool)
        .await?;
        pending_topics.clear();
        for r in rows {
            if let Some(a_id) = r.assignment_id {
                assignment_ids.insert(a_id);
                if r.workflow_state != "deleted" {
                    cw.topic_by_assignment.entry(a_id).or_insert(r.id);
                }
            }
            if let Some(rt) = r.root_topic_id {
                if !cw.discussion_topics.contains_key(&rt) && !topic_ids.contains(&rt) {
                    topic_ids.insert(rt);
                    pending_topics.push(rt);
                }
            }
            let context = match r.context_type.as_str() {
                "Course" => TopicContext::Course(CourseId(r.context_id)),
                "Group" => TopicContext::Group(r.context_id),
                _ => TopicContext::Other,
            };
            cw.discussion_topics.insert(
                r.id,
                DiscussionTopic {
                    id: r.id,
                    context,
                    is_announcement: r.kind.as_deref() == Some("Announcement"),
                    user_id: r.user_id.map(UserId),
                    workflow_state: r.workflow_state,
                    delayed_post_at: r.delayed_post_at,
                    unlock_at: r.unlock_at,
                    lock_at: r.lock_at,
                    locked: r.locked.unwrap_or(false),
                    could_be_locked: r.could_be_locked.unwrap_or(false),
                    assignment_id: r.assignment_id,
                    root_topic_id: r.root_topic_id,
                    group_category_id: r.group_category_id,
                    allow_rating: r.allow_rating.unwrap_or(false),
                    only_graders_can_rate: r.only_graders_can_rate.unwrap_or(false),
                    is_section_specific: r.is_section_specific.unwrap_or(false),
                    only_visible_to_overrides: r.only_visible_to_overrides,
                    threaded_or_has_replies: r.threaded_or_has_replies,
                    has_checkpoints: r.has_checkpoints,
                },
            );
        }
    }

    // 4. Assignments
    let a_vec: Vec<i64> = assignment_ids.iter().copied().collect();
    if !a_vec.is_empty() {
        let rows: Vec<AssignmentRow> = sqlx::query_as(
            "SELECT id, context_id, workflow_state, submission_types, due_at, unlock_at, lock_at,
                    could_be_locked, only_visible_to_overrides, group_category_id, moderated_grading,
                    grades_published_at, final_grader_id, peer_reviews,
                    peer_review_submission_required, turnitin_settings
             FROM public.assignments WHERE id = ANY($1)",
        )
        .bind(&a_vec)
        .fetch_all(pool)
        .await?;
        for r in rows {
            cw.assignments.insert(
                r.id,
                Assignment {
                    id: r.id,
                    course_id: CourseId(r.context_id),
                    workflow_state: r.workflow_state,
                    submission_types: r.submission_types,
                    due_at: r.due_at,
                    unlock_at: r.unlock_at,
                    lock_at: r.lock_at,
                    could_be_locked: r.could_be_locked.unwrap_or(false),
                    only_visible_to_overrides: r.only_visible_to_overrides,
                    group_category_id: r.group_category_id,
                    moderated_grading: r.moderated_grading,
                    grades_published_at: r.grades_published_at,
                    final_grader_id: r.final_grader_id.map(UserId),
                    peer_reviews: r.peer_reviews.unwrap_or(false),
                    peer_review_submission_required: r
                        .peer_review_submission_required
                        .unwrap_or(false),
                    turnitin_settings: Settings::parse(r.turnitin_settings.as_deref()),
                },
            );
        }
    }

    // Fix up submission.course_id from assignment if submission.course_id was NULL
    for sub in cw.submissions.values_mut() {
        if sub.course_id.0 == 0 {
            if let Some(a) = cw.assignments.get(&sub.assignment_id) {
                sub.course_id = a.course_id;
            }
        }
    }

    // 5. All active submissions for loaded assignments (needed for excused_for?, submitted?, in_closed_grading_period?)
    if !a_vec.is_empty() {
        let sub_rows: Vec<(i64, i64, Option<bool>, Option<String>, Option<i64>)> = sqlx::query_as(
            "SELECT assignment_id, user_id, excused, submission_type, grading_period_id
             FROM public.submissions
             WHERE assignment_id = ANY($1) AND workflow_state <> 'deleted'
             ORDER BY id",
        )
        .bind(&a_vec)
        .fetch_all(pool)
        .await?;
        for (a_id, u_id, excused, sub_type, gp_id) in sub_rows {
            let u = UserId(u_id);
            cw.submissions_by_assignment_user
                .entry((a_id, u))
                .or_insert(SubmissionSummary {
                    excused: excused.unwrap_or(false),
                    has_submission: sub_type.is_some(),
                });
            cw.active_submissions_by_assignment
                .entry(a_id)
                .or_default()
                .push((u, gp_id));
        }

        // Non-vericite tool lookups
        let lookups: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT assignment_id FROM public.assignment_configuration_tool_lookups
             WHERE assignment_id = ANY($1) AND COALESCE(tool_product_code, '') <> 'vericite'",
        )
        .bind(&a_vec)
        .fetch_all(pool)
        .await?;
        cw.non_vericite_tool_lookups.extend(lookups);
    }

    // 6. AssessmentRequests for loaded submissions
    if !sub_ids.is_empty() {
        let reqs: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT asset_id, assessor_id FROM public.assessment_requests
             WHERE asset_type = 'Submission' AND asset_id = ANY($1)",
        )
        .bind(&sub_ids)
        .fetch_all(pool)
        .await?;
        cw.assessment_requests = reqs
            .into_iter()
            .map(|(s, u)| (s, UserId(u)))
            .collect();
    }

    // 7. DiscussionTopic section visibilities & active entries check
    let dt_vec: Vec<i64> = cw.discussion_topics.keys().copied().collect();
    if !dt_vec.is_empty() {
        let vis: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT discussion_topic_id, course_section_id
             FROM public.discussion_topic_section_visibilities
             WHERE discussion_topic_id = ANY($1) AND workflow_state = 'active'",
        )
        .bind(&dt_vec)
        .fetch_all(pool)
        .await?;
        for (dt_id, sec_id) in vis {
            cw.topic_section_visibilities
                .entry(dt_id)
                .or_default()
                .push(sec_id);
        }

        let has_entries: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT discussion_topic_id FROM public.discussion_entries
             WHERE discussion_topic_id = ANY($1) AND workflow_state <> 'deleted'",
        )
        .bind(&dt_vec)
        .fetch_all(pool)
        .await?;
        cw.topic_has_active_entries.extend(has_entries);
    }

    // 8. Context module tags for assignments & discussion_topics
    let mut module_ids: BTreeSet<i64> = BTreeSet::new();
    if !a_vec.is_empty() {
        let tags: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT t.content_id, t.context_module_id
             FROM public.content_tags t
             JOIN public.context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
             WHERE t.content_type = 'Assignment' AND t.content_id = ANY($1)
               AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'",
        )
        .bind(&a_vec)
        .fetch_all(pool)
        .await?;
        for (a_id, m_id) in tags {
            cw.assignment_modules.entry(a_id).or_default().push(m_id);
            module_ids.insert(m_id);
        }
    }
    if !dt_vec.is_empty() {
        let tags: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT t.content_id, t.context_module_id
             FROM public.content_tags t
             JOIN public.context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
             WHERE t.content_type = 'DiscussionTopic' AND t.content_id = ANY($1)
               AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'",
        )
        .bind(&dt_vec)
        .fetch_all(pool)
        .await?;
        for (dt_id, m_id) in tags {
            cw.topic_modules.entry(dt_id).or_default().push(m_id);
            if let Some(a_id) = cw.discussion_topics.get(&dt_id).and_then(|d| d.assignment_id) {
                cw.assignment_modules.entry(a_id).or_default().push(m_id);
            }
            module_ids.insert(m_id);
        }
    }

    let (mut quiz_id, mut page_id) = (None, None);
    if let Some(item) = item {
        let (kind, id) = match item {
            AvailabilityItem::Quiz(id) => {
                quiz_id = Some(id);
                ("Quizzes::Quiz", id)
            }
            AvailabilityItem::WikiPage(id) => {
                page_id = Some(id);
                ("WikiPage", id)
            }
        };
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT t.context_module_id FROM public.content_tags t
             JOIN public.context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
             WHERE t.content_type = $1 AND t.content_id = $2
               AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'",
        )
        .bind(kind)
        .bind(id)
        .fetch_all(pool)
        .await?;
        module_ids.extend(ids.iter().copied());
        cw.item_modules.insert(item, ids);
    }

    // 9. Active AssignmentOverrides & AssignmentOverrideStudents
    let mod_vec: Vec<i64> = module_ids.into_iter().collect();
    if item.is_some() || !a_vec.is_empty() || !dt_vec.is_empty() || !mod_vec.is_empty() {
        let ov_rows: Vec<OverrideRow> = sqlx::query_as(
            "SELECT id, assignment_id, discussion_topic_id, quiz_id, wiki_page_id, context_module_id, set_type, set_id,
                    due_at_overridden, due_at, unlock_at_overridden, unlock_at,
                    lock_at_overridden, lock_at, unassign_item
             FROM public.assignment_overrides
             WHERE workflow_state = 'active'
               AND (assignment_id = ANY($1) OR discussion_topic_id = ANY($2) OR context_module_id = ANY($3)
                    OR quiz_id = $4 OR wiki_page_id = $5)
             ORDER BY id",
        )
        .bind(&a_vec)
        .bind(&dt_vec)
        .bind(&mod_vec)
        .bind(quiz_id)
        .bind(page_id)
        .fetch_all(pool)
        .await?;
        let ov_ids: Vec<i64> = ov_rows.iter().map(|r| r.id).collect();
        for r in ov_rows {
            cw.overrides.push(AssignmentOverride {
                id: r.id,
                assignment_id: r.assignment_id,
                discussion_topic_id: r.discussion_topic_id,
                quiz_id: r.quiz_id,
                wiki_page_id: r.wiki_page_id,
                context_module_id: r.context_module_id,
                set_type: r.set_type.unwrap_or_default(),
                set_id: r.set_id,
                due_at_overridden: r.due_at_overridden,
                due_at: r.due_at,
                unlock_at_overridden: r.unlock_at_overridden,
                unlock_at: r.unlock_at,
                lock_at_overridden: r.lock_at_overridden,
                lock_at: r.lock_at,
                unassign_item: r.unassign_item,
            });
        }
        if !ov_ids.is_empty() {
            let aos_rows: Vec<(i64, Option<i64>, Option<i64>, Option<i64>, i64)> = sqlx::query_as(
                "SELECT assignment_override_id, assignment_id, discussion_topic_id, context_module_id, user_id
                 FROM public.assignment_override_students
                 WHERE assignment_override_id = ANY($1) AND workflow_state <> 'deleted'
                 ORDER BY id",
            )
            .bind(&ov_ids)
            .fetch_all(pool)
            .await?;
            cw.override_students = aos_rows
                .into_iter()
                .map(|(ao_id, a_id, dt_id, cm_id, u_id)| AssignmentOverrideStudent {
                    assignment_override_id: ao_id,
                    assignment_id: a_id,
                    discussion_topic_id: dt_id,
                    context_module_id: cm_id,
                    user_id: UserId(u_id),
                })
                .collect();
        }
    }

    // 10. Courses involved (all courses in facts.courses plus any referenced by assignments/topics)
    let mut course_ids: BTreeSet<i64> = facts.courses.keys().map(|c| c.0).collect();
    for a in cw.assignments.values() {
        course_ids.insert(a.course_id.0);
    }
    for dt in cw.discussion_topics.values() {
        if let TopicContext::Course(c) = dt.context {
            course_ids.insert(c.0);
        }
    }

    // 11. Groups & GroupCategories & GroupMemberships
    let mut group_ids: BTreeSet<i64> = draft_group.into_iter().collect();
    for dt in cw.discussion_topics.values() {
        if let TopicContext::Group(g) = dt.context {
            group_ids.insert(g);
        }
    }
    for ov in &cw.overrides {
        if ov.set_type == "Group" {
            if let Some(g) = ov.set_id {
                group_ids.insert(g);
            }
        }
    }
    let course_vec: Vec<i64> = course_ids.iter().copied().collect();
    let group_vec: Vec<i64> = group_ids.iter().copied().collect();
    let group_rows: Vec<(i64, i64, String, String, Option<i64>, Option<i64>, Option<bool>, Option<String>)> =
        sqlx::query_as(
            "SELECT id, context_id, context_type, workflow_state, group_category_id, leader_id,
                    non_collaborative, join_level
             FROM public.groups
             WHERE id = ANY($1) OR (context_type = 'Course' AND context_id = ANY($2))",
        )
        .bind(&group_vec)
        .bind(&course_vec)
        .fetch_all(pool)
        .await?;
    let mut gc_ids: BTreeSet<i64> = BTreeSet::new();
    for (id, ctx_id, ctx_type, ws, gc_id, leader_id, non_collab, join_level) in group_rows {
        let context = match ctx_type.as_str() {
            "Course" => {
                course_ids.insert(ctx_id);
                GroupContext::Course(CourseId(ctx_id))
            }
            "Account" => GroupContext::Account(AccountId(ctx_id)),
            _ => GroupContext::Other,
        };
        if let Some(gc) = gc_id {
            gc_ids.insert(gc);
        }
        group_ids.insert(id);
        cw.groups.insert(
            id,
            Group {
                id,
                context,
                workflow_state: ws,
                group_category_id: gc_id,
                leader_id: leader_id.map(UserId),
                non_collaborative: non_collab.unwrap_or(false),
                join_level,
            },
        );
    }
    let gc_vec: Vec<i64> = gc_ids.into_iter().collect();
    if !gc_vec.is_empty() {
        let gc_rows: Vec<(i64, Option<String>, Option<bool>)> = sqlx::query_as(
            "SELECT id, role, non_collaborative FROM public.group_categories WHERE id = ANY($1)",
        )
        .bind(&gc_vec)
        .fetch_all(pool)
        .await?;
        for (id, role, non_collab) in gc_rows {
            cw.group_categories.insert(
                id,
                GroupCategory {
                    id,
                    role,
                    non_collaborative: non_collab.unwrap_or(false),
                },
            );
        }
    }
    let all_group_vec: Vec<i64> = group_ids.into_iter().collect();
    if !all_group_vec.is_empty() {
        let gm_rows: Vec<(i64, i64, Option<bool>)> = sqlx::query_as(
            "SELECT group_id, user_id, moderator FROM public.group_memberships
             WHERE group_id = ANY($1) AND workflow_state = 'accepted'",
        )
        .bind(&all_group_vec)
        .fetch_all(pool)
        .await?;
        cw.group_memberships = gm_rows
            .into_iter()
            .map(|(g, u, m)| GroupMembership {
                group_id: g,
                user_id: UserId(u),
                moderator: m.unwrap_or(false),
            })
            .collect();
    }

    // 12. Course sections, PostPolicies, GradingPeriods, and CwEnrollments for all loaded courses
    let course_vec: Vec<i64> = course_ids.into_iter().collect();
    if !course_vec.is_empty() {
        let sec_rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT course_id, id FROM public.course_sections
             WHERE course_id = ANY($1) AND workflow_state = 'active'",
        )
        .bind(&course_vec)
        .fetch_all(pool)
        .await?;
        for (c_id, s_id) in sec_rows {
            cw.active_course_sections
                .entry(CourseId(c_id))
                .or_default()
                .push(s_id);
        }

        let pp_rows: Vec<(Option<i64>, Option<i64>, bool)> = sqlx::query_as(
            "SELECT course_id, assignment_id, post_manually FROM public.post_policies
             WHERE course_id = ANY($1) OR assignment_id = ANY($2)",
        )
        .bind(&course_vec)
        .bind(&a_vec)
        .fetch_all(pool)
        .await?;
        cw.post_policies = pp_rows
            .into_iter()
            .map(|(c, a, pm)| PostPolicy {
                course_id: c.map(CourseId),
                assignment_id: a,
                post_manually: pm,
            })
            .collect();

        // Courses with grading periods (either direct course grading_period_group or via enrollment_term)
        let gp_courses: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT c.id FROM public.courses c
             LEFT JOIN public.grading_period_groups cgpg
               ON cgpg.course_id = c.id AND cgpg.workflow_state = 'active'
             LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id
             LEFT JOIN public.grading_period_groups tgpg
               ON tgpg.id = t.grading_period_group_id AND tgpg.workflow_state = 'active'
             WHERE c.id = ANY($1) AND (cgpg.id IS NOT NULL OR tgpg.id IS NOT NULL)",
        )
        .bind(&course_vec)
        .fetch_all(pool)
        .await?;
        cw.courses_with_grading_periods
            .extend(gp_courses.into_iter().map(CourseId));

        let enr_rows: Vec<CwEnrollmentRow> = sqlx::query_as(
            "SELECT e.user_id, e.course_id, e.course_section_id, e.type, e.workflow_state,
                    s.state, e.associated_user_id, e.limit_privileges_to_course_section,
                    e.temporary_enrollment_source_user_id
             FROM public.enrollments e
             LEFT JOIN public.enrollment_states s ON s.enrollment_id = e.id
             WHERE e.course_id = ANY($1)
             ORDER BY e.id",
        )
        .bind(&course_vec)
        .fetch_all(pool)
        .await?;
        for e in enr_rows {
            let Some(kind) = EnrollmentType::parse(&e.kind) else {
                continue;
            };
            cw.cw_enrollments.push(CwEnrollment {
                user_id: UserId(e.user_id),
                course_id: CourseId(e.course_id),
                course_section_id: e.course_section_id,
                kind,
                workflow_state: e.workflow_state,
                date_state: e
                    .state
                    .as_deref()
                    .and_then(DateState::parse)
                    .unwrap_or(DateState::Missing),
                associated_user_id: e.associated_user_id.map(UserId),
                limit_privileges_to_course_section: e
                    .limit_privileges_to_course_section
                    .unwrap_or(false),
                is_temporary: e.temporary_enrollment_source_user_id.is_some(),
            });
        }
    }

    // 13. GradingPeriods referenced by any submission
    let mut gp_ids: BTreeSet<i64> = BTreeSet::new();
    for s in cw.submissions.values() {
        if let Some(gp) = s.grading_period_id {
            gp_ids.insert(gp);
        }
    }
    for list in cw.active_submissions_by_assignment.values() {
        for &(_, gp) in list {
            if let Some(gp) = gp {
                gp_ids.insert(gp);
            }
        }
    }
    let gp_vec: Vec<i64> = gp_ids.into_iter().collect();
    if !gp_vec.is_empty() {
        let rows: Vec<(i64, String, Option<NaiveDateTime>, NaiveDateTime)> = sqlx::query_as(
            "SELECT id, workflow_state, close_date, end_date
             FROM public.grading_periods WHERE id = ANY($1)",
        )
        .bind(&gp_vec)
        .fetch_all(pool)
        .await?;
        for (id, ws, close_date, end_date) in rows {
            cw.grading_periods.insert(
                id,
                GradingPeriod {
                    id,
                    workflow_state_active: ws == "active",
                    close_date,
                    end_date,
                },
            );
        }
    }

    Ok(())
}

/// Helper predicates shared by Assignment, Submission, DiscussionTopic, and DiscussionEntry.
impl<'a> Policy<'a> {
    pub(crate) fn course(&self, id: CourseId) -> &'a Course {
        self.facts
            .courses
            .get(&id)
            .unwrap_or_else(|| panic!("course {id:?} not loaded"))
    }

    pub(crate) fn cw_assignment(&self, id: i64) -> &'a Assignment {
        self.facts
            .coursework
            .assignments
            .get(&id)
            .unwrap_or_else(|| panic!("assignment {id} not loaded"))
    }

    pub(crate) fn cw_topic(&self, id: i64) -> &'a DiscussionTopic {
        self.facts
            .coursework
            .discussion_topics
            .get(&id)
            .unwrap_or_else(|| panic!("discussion_topic {id} not loaded"))
    }

    pub(crate) fn cw_group(&self, id: i64) -> &'a Group {
        self.facts
            .coursework
            .groups
            .get(&id)
            .unwrap_or_else(|| panic!("group {id} not loaded"))
    }

    /// `Course#account_users_for(user)` (same logic as `course.rs`).
    pub(crate) fn cw_course_account_users(
        &self,
        c: &Course,
        user: UserId,
    ) -> Vec<&'a crate::facts::AccountUser> {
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
            .collect()
    }

    /// `Course#account_membership_allows(user, permission = nil)`.
    pub(crate) fn cw_account_membership_allows(
        &self,
        c: &Course,
        user: Option<UserId>,
        perm: Option<&'static PermissionDef>,
    ) -> bool {
        let Some(user) = user else {
            return false;
        };
        let aus = self.cw_course_account_users(c, user);
        match perm {
            None => !aus.is_empty(),
            Some(perm) => aus.iter().any(|au| {
                self.role_allows(PermContext::Course(c.id), perm, au.role, Some(au.account))
            }),
        }
    }

    /// `Account#limited_access_for_user?(user)`
    pub(crate) fn limited_access_for_user(&self, account_id: AccountId, user: Option<UserId>) -> bool {
        let Some(user) = user else {
            return false;
        };
        let account = self.account(account_id);
        if !account.active {
            return false;
        }
        let root = self.root_of(account_id);
        if !(self.feature_enabled(root, "allow_limited_access_for_students")
            && account.settings.truthy("enable_limited_access_for_students"))
        {
            return false;
        }
        self.facts.enrollments.iter().any(|e| {
            e.user == user
                && matches!(
                    e.kind,
                    EnrollmentType::Student | EnrollmentType::StudentView
                )
                && !e.deleted()
                && self
                    .facts
                    .courses
                    .get(&e.course)
                    .is_some_and(|c| c.account == account_id)
        })
    }

    /// `Course#enable_course_paces?`
    pub(crate) fn course_enable_paces(&self, c: &Course) -> bool {
        c.settings.truthy("enable_course_paces")
    }

    /// `Course#lock_all_announcements` (inherited from account if unset on course).
    pub(crate) fn course_lock_all_announcements(&self, c: &Course) -> bool {
        let (acct_val, acct_locked) =
            self.inherited_setting(c.account, "lock_all_announcements", false);
        if acct_locked {
            return acct_val;
        }
        match c.settings.get("lock_all_announcements") {
            Some(_) => c.settings.truthy("lock_all_announcements"),
            None => acct_val,
        }
    }

    /// `Course#user_is_admin?(user)`: non-deleted, active (`workflow_state == "active"`) admin enrollment.
    pub(crate) fn course_user_is_admin(&self, c: &Course, user: Option<UserId>) -> bool {
        let Some(user) = user else {
            return false;
        };
        self.facts.enrollments.iter().any(|e| {
            e.user == user
                && e.course == c.id
                && e.workflow_state == "active"
                && e.kind.admin()
        })
    }

    /// `Course#user_is_instructor?(user)`: active_by_date Teacher/TA enrollment.
    pub(crate) fn course_user_is_instructor(&self, c: &Course, user: Option<UserId>) -> bool {
        let Some(user) = user else {
            return false;
        };
        self.course_enrollments(c, Some(user))
            .any(|e| e.active_by_date() && e.kind.instructor())
    }

    /// `Course#user_has_been_admin?(user)`: any non-deleted Teacher/TA/Designer enrollment.
    pub(crate) fn course_user_has_been_admin(&self, c: &Course, user: UserId) -> bool {
        self.course_enrollments(c, Some(user))
            .any(|e| e.kind.admin())
    }

    /// `Course#user_has_been_observer?(user)`: any non-deleted, non-rejected ObserverEnrollment.
    pub(crate) fn course_user_has_been_observer(&self, c: &Course, user: UserId) -> bool {
        self.course_enrollments(c, Some(user))
            .any(|e| e.kind == EnrollmentType::Observer && e.workflow_state != "rejected")
    }

    /// `Course#user_has_been_student?(user)`: any non-deleted Student/StudentView enrollment.
    pub(crate) fn course_user_has_been_student(&self, c: &Course, user: UserId) -> bool {
        self.course_enrollments(c, Some(user)).any(|e| {
            matches!(
                e.kind,
                EnrollmentType::Student | EnrollmentType::StudentView
            )
        })
    }

    /// `Course#user_has_no_enrollments?(user)`: no non-deleted enrollments in the course.
    pub(crate) fn course_user_has_no_enrollments(&self, c: &Course, user: UserId) -> bool {
        self.course_enrollments(c, Some(user)).next().is_none()
    }

    /// `Course#includes_user?(user)` (default scope: `enrollments` = non-deleted).
    pub(crate) fn course_includes_user(&self, c: &Course, user: UserId) -> bool {
        self.course_enrollments(c, Some(user)).next().is_some()
    }

    /// `Course#user_can_manage_own_discussion_posts?(user)`
    pub(crate) fn course_user_can_manage_own_discussion_posts(
        &self,
        c: &Course,
        user: Option<UserId>,
    ) -> bool {
        c.settings.not_false("allow_student_discussion_editing")
            || self.course_user_is_instructor(c, user)
    }

    /// `Course#section_visibilities_for(user, excluded_workflows)`
    pub(crate) fn section_visibilities_for(
        &self,
        course_id: CourseId,
        user: Option<UserId>,
        excluded: &[&str],
    ) -> Vec<&'a CwEnrollment> {
        let Some(user) = user else {
            return vec![];
        };
        self.facts
            .coursework
            .cw_enrollments
            .iter()
            .filter(|e| {
                e.course_id == course_id
                    && e.user_id == user
                    && !excluded.contains(&e.workflow_state.as_str())
                    && (!e.is_temporary || e.active_by_date())
            })
            .collect()
    }

    /// `Course#visibility_limited_to_course_sections?(user)`
    pub(crate) fn visibility_limited_to_course_sections(
        &self,
        course_id: CourseId,
        user: Option<UserId>,
    ) -> bool {
        let vis = self.section_visibilities_for(
            course_id,
            user,
            &["deleted", "rejected", "inactive"],
        );
        vis.iter().all(|e| e.limit_privileges_to_course_section)
    }

    /// `Course#course_section_visibility(user, excluded)` -> `None` means `:all`, `Some(ids)` means restricted to `ids`.
    pub(crate) fn course_section_visibility(
        &self,
        c: &Course,
        user: Option<UserId>,
        excluded: &[&str],
    ) -> Option<Vec<i64>> {
        let vis = self.section_visibilities_for(c.id, user, excluded);
        let has_read_roster = self.grants(c, user, "read_roster");
        let visibility_limited =
            !vis.is_empty() && vis.iter().all(|e| e.limit_privileges_to_course_section);
        let has_admin = if visibility_limited || !has_read_roster {
            ["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]
                .iter()
                .any(|r| self.grants(c, user, r))
        } else {
            false
        };
        let level = if !has_read_roster && !has_admin {
            "restricted"
        } else if visibility_limited {
            if has_admin {
                "sections"
            } else {
                "sections_limited"
            }
        } else if has_admin {
            "full"
        } else {
            "limited"
        };
        let all_student_or_obs = !vis.is_empty()
            && vis.iter().all(|e| {
                matches!(
                    e.kind,
                    EnrollmentType::Student
                        | EnrollmentType::StudentView
                        | EnrollmentType::Observer
                )
            });
        if matches!(level, "restricted" | "sections") || all_student_or_obs {
            let mut ids: Vec<i64> = vis.iter().map(|e| e.course_section_id).collect();
            ids.sort();
            Some(ids)
        } else {
            None // :all
        }
    }

    /// `ObserverEnrollment.observed_student_ids(course, user)`
    pub(crate) fn observed_student_ids(&self, course_id: CourseId, user: UserId) -> Vec<UserId> {
        self.facts
            .coursework
            .cw_enrollments
            .iter()
            .filter(|e| {
                e.course_id == course_id
                    && e.user_id == user
                    && e.kind == EnrollmentType::Observer
                    && !matches!(e.workflow_state.as_str(), "rejected" | "deleted")
            })
            .filter_map(|e| e.associated_user_id)
            .collect()
    }

    /// `Group#grants_right?(user, right)` for the rights DiscussionTopic / DiscussionEntry ask of a Group context.
    pub(crate) fn group_grants(&self, g: &Group, user: Option<UserId>, right: &str) -> bool {
        if g.non_collaborative {
            let ctx_read = match g.context {
                GroupContext::Course(cid) => self.grants(self.course(cid), user, "read"),
                GroupContext::Account(aid) => self.grants(self.account(aid), user, "read"),
                GroupContext::Other => false,
            };
            let ctx_tags = match g.context {
                GroupContext::Course(cid) => {
                    let c = self.course(cid);
                    ["manage_tags_add", "manage_tags_manage", "manage_tags_delete"]
                        .iter()
                        .any(|r| self.grants(c, user, r))
                }
                GroupContext::Account(aid) => {
                    let a = self.account(aid);
                    ["manage_tags_add", "manage_tags_manage", "manage_tags_delete"]
                        .iter()
                        .any(|r| self.grants(a, user, r))
                }
                GroupContext::Other => false,
            };
            if ctx_read && ctx_tags && user.is_some() {
                return matches!(right, "read" | "read_roster");
            }
            return false;
        }

        // First block: !non_collaborative && user && can_participate(user) && has_member(user)
        let is_member = user.is_some_and(|u| self.group_has_member(g.id, u));
        if is_member
            && matches!(
                right,
                "participate"
                    | "manage_calendar"
                    | "manage_course_content_add"
                    | "manage_course_content_edit"
                    | "manage_course_content_delete"
                    | "manage_files_add"
                    | "manage_files_edit"
                    | "manage_files_delete"
                    | "manage_wiki_create"
                    | "manage_wiki_delete"
                    | "manage_wiki_update"
                    | "post_to_forum"
                    | "create_collaborations"
                    | "create_forum"
            )
            && user.is_some_and(|u| self.group_can_participate(g, u))
        {
            return true;
        }

        // Second block: additional policy requires Account context or context.grants_right?(user, :read)
        let ctx_allows_additional = match g.context {
            GroupContext::Account(_) => true,
            GroupContext::Course(cid) => self.grants(self.course(cid), user, "read"),
            GroupContext::Other => false,
        };
        if !ctx_allows_additional {
            return false;
        }

        let ctx_grants = |r: &str| match g.context {
            GroupContext::Course(cid) => self.grants(self.course(cid), user, r),
            GroupContext::Account(aid) => self.grants(self.account(aid), user, r),
            GroupContext::Other => false,
        };

        if is_member
            && matches!(
                right,
                "read_forum"
                    | "read"
                    | "read_announcements"
                    | "read_roster"
                    | "view_unpublished_items"
                    | "read_files"
            )
        {
            return true;
        }
        if right == "moderate_forum"
            && is_member
            && (matches!(g.context, GroupContext::Other) || ctx_grants("moderate_forum"))
        {
            return true;
        }
        if user.is_some_and(|u| self.group_has_moderator(g.id, u))
            && matches!(
                right,
                "delete"
                    | "manage"
                    | "allow_course_admin_actions"
                    | "manage_students"
                    | "moderate_forum"
                    | "update"
            )
        {
            return true;
        }
        if right == "update" && user.is_some() && g.leader_id == user {
            return true;
        }
        if right == "participate_as_student" && ctx_grants("participate_as_student") {
            return true;
        }
        if matches!(right, "read" | "read_files" | "create") && ctx_grants("manage_groups_add") {
            return true;
        }
        if matches!(
            right,
            "read"
                | "update"
                | "create_collaborations"
                | "manage"
                | "allow_course_admin_actions"
                | "manage_calendar"
                | "manage_course_content_add"
                | "manage_course_content_edit"
                | "manage_course_content_delete"
                | "manage_files_add"
                | "manage_files_edit"
                | "manage_files_delete"
                | "manage_students"
                | "manage_wiki_create"
                | "manage_wiki_delete"
                | "manage_wiki_update"
                | "moderate_forum"
                | "post_to_forum"
                | "create_forum"
                | "read_forum"
                | "read_announcements"
                | "read_roster"
                | "send_messages"
                | "send_messages_all"
                | "view_unpublished_items"
                | "read_files"
        ) && ctx_grants("manage_groups_manage")
        {
            return true;
        }
        if matches!(right, "read" | "read_files" | "delete") && ctx_grants("manage_groups_delete") {
            return true;
        }
        if right == "post_to_forum" && ctx_grants("read_as_admin") && ctx_grants("post_to_forum") {
            return true;
        }
        if right == "create_forum" && ctx_grants("read_as_admin") && ctx_grants("create_forum") {
            return true;
        }
        if matches!(
            right,
            "read" | "read_forum" | "read_announcements" | "read_roster" | "read_files"
        ) && ctx_grants("view_group_pages")
        {
            return true;
        }
        if right == "read_as_admin" && ctx_grants("read_as_admin") {
            return true;
        }
        false
    }

    pub(crate) fn group_has_member(&self, group_id: i64, user: UserId) -> bool {
        self.facts
            .coursework
            .group_memberships
            .iter()
            .any(|gm| gm.group_id == group_id && gm.user_id == user)
    }

    pub(crate) fn group_has_moderator(&self, group_id: i64, user: UserId) -> bool {
        self.facts
            .coursework
            .group_memberships
            .iter()
            .any(|gm| gm.group_id == group_id && gm.user_id == user && gm.moderator)
    }

    pub(crate) fn group_can_participate(&self, g: &Group, user: UserId) -> bool {
        if g.group_category_id
            .and_then(|id| self.facts.coursework.group_categories.get(&id))
            .is_some_and(GroupCategory::communities)
        {
            return true;
        }
        match g.context {
            GroupContext::Course(cid) => self
                .course_enrollments(self.course(cid), Some(user))
                .any(|e| e.kind != EnrollmentType::StudentView && e.active_by_date()),
            GroupContext::Account(aid) => {
                let root = self.root_of(aid);
                self.facts
                    .user_accounts
                    .iter()
                    .any(|(u, a, _)| *u == user && *a == root)
            }
            GroupContext::Other => false,
        }
    }

    /// DifferentiableAssignment.filter leaves a public viewer, teacher or
    /// observer without observees on the original course relation.
    pub fn filter_differentiated(&self, user: Option<UserId>, course: &Course) -> bool {
        user.is_some_and(|u| {
            !self.teacher_or_public_user(u, course)
                && (!self.course_user_has_been_observer(course, u)
                    || !self.observed_student_ids(course.id, u).is_empty())
        })
    }

    /// `DifferentiableAssignment.teacher_or_public_user?(user, context)`
    pub(crate) fn teacher_or_public_user(&self, user: UserId, course: &Course) -> bool {
        if !self.course_includes_user(course, user) {
            return true;
        }
        [
            "read_as_admin",
            "manage_grades",
            "manage_assignments_add",
            "manage_assignments_edit",
            "manage_assignments_delete",
            "manage_course_content_add",
            "manage_course_content_edit",
            "manage_course_content_delete",
        ]
        .iter()
        .any(|r| self.grants(course, Some(user), r))
    }

    /// Availability part of `AssignmentOverrideApplicator.assignment_overridden_for`.
    pub fn item_availability(
        &self,
        item: AvailabilityItem,
        course: CourseId,
        user: UserId,
        unlock_at: Option<NaiveDateTime>,
        lock_at: Option<NaiveDateTime>,
        only_visible_to_overrides: bool,
    ) -> (Option<NaiveDateTime>, Option<NaiveDateTime>) {
        let (unlock, lock, _) = self.overridden_dates(
            OverrideTarget::Item(item),
            self.course(course),
            Some(user),
            unlock_at,
            lock_at,
            None,
            only_visible_to_overrides,
            None,
        );
        (unlock, lock)
    }

    /// Computes overridden `(unlock_at, lock_at, due_at)` for an assignment or discussion topic
    /// following `AssignmentOverrideApplicator.assignment_overridden_for`.
    pub(crate) fn overridden_dates(
        &self,
        target: OverrideTarget,
        course: &Course,
        user: Option<UserId>,
        base_unlock: Option<NaiveDateTime>,
        base_lock: Option<NaiveDateTime>,
        base_due: Option<NaiveDateTime>,
        only_visible_to_overrides: bool,
        group_category_id: Option<i64>,
    ) -> (Option<NaiveDateTime>, Option<NaiveDateTime>, Option<NaiveDateTime>) {
        let Some(user) = user else {
            return (base_unlock, base_lock, base_due);
        };
        let all_ovs = self.all_active_overrides_for(target);
        if all_ovs.is_empty() {
            return (base_unlock, base_lock, base_due);
        }
        let overrides = self.overrides_for_user(
            target,
            course,
            user,
            &all_ovs,
            group_category_id,
        );
        // Split at first unassign_item
        let overrides: Vec<&AssignmentOverride> = overrides
            .into_iter()
            .take_while(|o| !o.unassign_item)
            .collect();
        if overrides.is_empty() {
            return (base_unlock, base_lock, base_due);
        }

        let deprioritize = self.feature_enabled(
            self.site_admin(),
            "deprioritize_section_overrides_for_nonactive_enrollments",
        );
        let is_nonactive = |o: &AssignmentOverride| -> bool {
            if !deprioritize || o.set_type != "CourseSection" {
                return false;
            }
            let Some(sec_id) = o.set_id else {
                return false;
            };
            // Matches `course.enrollments.where(user:).pluck(:course_section_id, :workflow_state).to_h`
            let state = self
                .facts
                .coursework
                .cw_enrollments
                .iter()
                .filter(|e| {
                    e.course_id == course.id
                        && e.user_id == user
                        && e.workflow_state != "deleted"
                        && e.course_section_id == sec_id
                })
                .last()
                .map(|e| e.workflow_state.as_str());
            state.is_some_and(|s| s != "active")
        };

        let is_admin = self.course_user_has_been_admin(course, user)
            || self.course_user_has_no_enrollments(course, user);

        let pick_date = |ovs: Vec<&AssignmentOverride>,
                         base: Option<NaiveDateTime>,
                         get: fn(&AssignmentOverride) -> Option<NaiveDateTime>,
                         take_max: bool,
                         is_lock_at: bool|
         -> Option<NaiveDateTime> {
            let (nonactive, active): (Vec<_>, Vec<_>) =
                ovs.into_iter().partition(|o| is_nonactive(o));
            let pool = if !active.is_empty() {
                Some(active)
            } else if only_visible_to_overrides && !nonactive.is_empty() {
                Some(nonactive)
            } else {
                None
            };
            let Some(pool) = pool else {
                return base;
            };
            let selected = if let Some(adhoc) = pool.iter().find(|o| o.adhoc()) {
                if is_lock_at && is_admin {
                    None
                } else {
                    Some(*adhoc)
                }
            } else {
                None
            };
            let selected = selected.or_else(|| {
                if let Some(nil_ov) = pool.iter().find(|o| get(o).is_none()) {
                    Some(*nil_ov)
                } else if take_max {
                    pool.iter().max_by_key(|o| get(o)).copied()
                } else {
                    pool.iter().min_by_key(|o| get(o)).copied()
                }
            });
            match selected {
                Some(o) if !o.unassign_item => get(o),
                _ => base,
            }
        };

        let unlock_ovs: Vec<&AssignmentOverride> = overrides
            .iter()
            .copied()
            .filter(|o| o.unlock_at_overridden && !o.availability_expired(self.now()))
            .collect();
        let unlock_at = pick_date(unlock_ovs, base_unlock, |o| o.unlock_at, false, false);

        let lock_ovs: Vec<&AssignmentOverride> = overrides
            .iter()
            .copied()
            .filter(|o| o.lock_at_overridden)
            .collect();
        let lock_at = pick_date(lock_ovs, base_lock, |o| o.lock_at, true, true);

        let all_from_modules = overrides.iter().all(|o| o.context_module_id.is_some());
        let due_ovs: Vec<&AssignmentOverride> = if all_from_modules {
            overrides.clone()
        } else {
            overrides
                .iter()
                .copied()
                .filter(|o| o.due_at_overridden)
                .collect()
        };
        let mut due_at = pick_date(due_ovs, base_due, |o| o.due_at, true, false);

        // Teacher lenient due_at adjustment (Assignment only)
        if matches!(target, OverrideTarget::Assignment(_))
            && is_admin
            && [
                "manage_assignments_add",
                "manage_assignments_edit",
                "manage_assignments_delete",
            ]
            .iter()
            .any(|r| self.grants(course, Some(user), r))
        {
            let mut ov_secs: Vec<i64> = overrides
                .iter()
                .filter(|o| o.set_type == "CourseSection")
                .filter_map(|o| o.set_id)
                .collect();
            ov_secs.sort();
            let mut course_secs = self
                .facts
                .coursework
                .active_course_sections
                .get(&course.id)
                .cloned()
                .unwrap_or_default();
            course_secs.sort();
            if ov_secs != course_secs {
                let course_ov_due = overrides
                    .iter()
                    .find(|o| o.set_type == "Course")
                    .and_then(|o| o.due_at);
                let base_or_course = course_ov_due.or(base_due);
                due_at = match (base_or_course, due_at) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    _ => None,
                };
            }
        }

        (unlock_at, lock_at, due_at)
    }

    /// `AssignmentOverrideApplicator.overrides_for_assignment_and_user(assignment, user)`
    /// as override ids, in the applicator's priority order.
    pub fn assignment_overrides_for_user(&self, a: &Assignment, user: Option<UserId>) -> Vec<i64> {
        let Some(u) = user else {
            return vec![];
        };
        let target = OverrideTarget::Assignment(a.id);
        let all = self.all_active_overrides_for(target);
        if all.is_empty() {
            return vec![];
        }
        let c = self.course(a.course_id);
        self.overrides_for_user(target, c, u, &all, a.group_category_id)
            .iter()
            .map(|o| o.id)
            .collect()
    }

    fn override_modules(&self, target: OverrideTarget) -> &[i64] {
        let cw = &self.facts.coursework;
        match target {
            OverrideTarget::Assignment(id) => cw.assignment_modules.get(&id),
            OverrideTarget::DiscussionTopic(id) => cw.topic_modules.get(&id),
            OverrideTarget::Item(item) => cw.item_modules.get(&item),
        }
        .map(Vec::as_slice)
        .unwrap_or_default()
    }

    pub(crate) fn all_active_overrides_for(&self, target: OverrideTarget) -> Vec<&'a AssignmentOverride> {
        let mod_ids = self.override_modules(target);
        self.facts
            .coursework
            .overrides
            .iter()
            .filter(|o| {
                let direct = match target {
                    OverrideTarget::Assignment(id) => o.assignment_id == Some(id),
                    OverrideTarget::DiscussionTopic(id) => o.discussion_topic_id == Some(id),
                    OverrideTarget::Item(AvailabilityItem::Quiz(id)) => o.quiz_id == Some(id),
                    OverrideTarget::Item(AvailabilityItem::WikiPage(id)) => o.wiki_page_id == Some(id),
                };
                direct || o.context_module_id.is_some_and(|m| mod_ids.contains(&m))
            })
            .collect()
    }

    /// `AssignmentOverrideApplicator.overrides_for_assignment_and_user(topic, user)` ids: Rails
    /// reads each kind with no ORDER BY, so ids order them within a kind.
    pub fn topic_overrides_for_user(&self, topic_id: i64, course_id: CourseId, user: UserId) -> Option<Vec<i64>> {
        let dt = self.facts.coursework.discussion_topics.get(&topic_id)?;
        let course = self.facts.courses.get(&course_id)?;
        let target = OverrideTarget::DiscussionTopic(topic_id);
        let all = self.all_active_overrides_for(target);
        let ovs = self.overrides_for_user(target, course, user, &all, dt.group_category_id);
        Some(ovs.iter().map(|o| o.id).collect())
    }

    fn overrides_for_user(
        &self,
        target: OverrideTarget,
        course: &Course,
        user: UserId,
        all_ovs: &[&'a AssignmentOverride],
        group_category_id: Option<i64>,
    ) -> Vec<&'a AssignmentOverride> {
        if (self.course_user_has_been_admin(course, user)
            || self.course_user_has_no_enrollments(course, user))
            && self.grants(course, Some(user), "read_as_admin")
        {
            // Admin sees all non-ADHOC overrides plus ADHOC overrides with at least one visible student.
            let mut out: Vec<&AssignmentOverride> = all_ovs
                .iter()
                .copied()
                .filter(|o| o.set_type != "ADHOC" && o.set_type != "Noop")
                .collect();
            for o in all_ovs.iter().copied().filter(|o| o.set_type == "ADHOC") {
                let has_student = self
                    .facts
                    .coursework
                    .override_students
                    .iter()
                    .any(|aos| aos.assignment_override_id == o.id);
                if has_student {
                    out.push(o);
                }
            }
            return out;
        }

        let mut out: Vec<&AssignmentOverride> = Vec::new();
        // 1. ADHOC override
        let direct_adhoc = self
            .facts
            .coursework
            .override_students
            .iter()
            .find(|aos| {
                aos.user_id == user
                    && match target {
                        OverrideTarget::Assignment(id) => aos.assignment_id == Some(id),
                        OverrideTarget::DiscussionTopic(id) => aos.discussion_topic_id == Some(id),
                        OverrideTarget::Item(_) => aos.context_module_id.is_none()
                            && all_ovs.iter().any(|o| o.id == aos.assignment_override_id),
                    }
            })
            .and_then(|aos| all_ovs.iter().copied().find(|o| o.id == aos.assignment_override_id));
        let adhoc = direct_adhoc.or_else(|| {
            let mod_ids = self.override_modules(target);
            self.facts
                .coursework
                .override_students
                .iter()
                .find(|aos| {
                    aos.user_id == user
                        && aos.context_module_id.is_some_and(|m| mod_ids.contains(&m))
                })
                .and_then(|aos| {
                    all_ovs
                        .iter()
                        .copied()
                        .find(|o| o.id == aos.assignment_override_id)
                })
        });
        if let Some(a) = adhoc {
            out.push(a);
        }

        let observed = self.observed_student_ids(course.id, user);
        if observed.is_empty() {
            // 2. Group overrides
            if let Some(gc_id) = group_category_id {
                let group_id = if self.course_user_has_been_student(course, user) {
                    self.facts
                        .coursework
                        .group_memberships
                        .iter()
                        .filter(|gm| gm.user_id == user)
                        .filter_map(|gm| self.facts.coursework.groups.get(&gm.group_id))
                        .find(|g| !g.deleted() && g.group_category_id == Some(gc_id))
                        .map(|g| g.id)
                } else {
                    self.facts
                        .coursework
                        .groups
                        .values()
                        // context.groups.where(group_category_id:).first
                        // orders collaborative groups by primary key.
                        .filter(|g| {
                            !g.non_collaborative
                                && g.context == GroupContext::Course(course.id)
                                && g.group_category_id == Some(gc_id)
                        })
                        .min_by_key(|g| g.id)
                        .map(|g| g.id)
                };
                if let Some(gid) = group_id {
                    out.extend(
                        all_ovs
                            .iter()
                            .copied()
                            .filter(|o| o.set_type == "Group" && o.set_id == Some(gid)),
                    );
                }
            }

            // 3. Differentiation tag (non-collaborative group) overrides
            if self
                .inherited_setting(course.account, "allow_assign_to_differentiation_tags", false)
                .0
            {
                let diff_groups: Vec<i64> = self
                    .facts
                    .coursework
                    .group_memberships
                    .iter()
                    .filter(|gm| gm.user_id == user)
                    .filter(|gm| {
                        self.facts
                            .coursework
                            .groups
                            .get(&gm.group_id)
                            .is_some_and(|g| !g.deleted() && g.non_collaborative)
                    })
                    .map(|gm| gm.group_id)
                    .collect();
                if !diff_groups.is_empty() {
                    out.extend(all_ovs.iter().copied().filter(|o| {
                        o.set_type == "Group" && o.set_id.is_some_and(|g| diff_groups.contains(&g))
                    }));
                }
            }

            // 4. Section overrides
            let mut section_ids: Vec<i64> =
                match self.course_section_visibility(course, Some(user), &["deleted"]) {
                    None => self
                        .facts
                        .coursework
                        .active_course_sections
                        .get(&course.id)
                        .cloned()
                        .unwrap_or_default(),
                    Some(ids) => ids,
                };
            for e in self.section_visibilities_for(course.id, Some(user), &["deleted"]) {
                if matches!(
                    e.kind,
                    EnrollmentType::Student
                        | EnrollmentType::Observer
                        | EnrollmentType::StudentView
                ) {
                    section_ids.push(e.course_section_id);
                }
            }
            out.extend(all_ovs.iter().copied().filter(|o| {
                o.set_type == "CourseSection"
                    && o.set_id.is_some_and(|s| section_ids.contains(&s))
            }));

            // 5. Course overrides
            let has_active_enrollment = self
                .facts
                .enrollments
                .iter()
                .any(|e| e.user == user && e.course == course.id && e.workflow_state == "active");
            if has_active_enrollment {
                out.extend(
                    all_ovs
                        .iter()
                        .copied()
                        .filter(|o| o.set_type == "Course" && o.set_id == Some(course.id.0)),
                );
            }
        } else {
            // Observer overrides: union of observed students' overrides
            let mut seen = HashSet::new();
            for student in observed {
                for ov in self.overrides_for_user(target, course, student, all_ovs, group_category_id)
                {
                    if seen.insert(ov.id) {
                        out.push(ov);
                    }
                }
            }
        }
        out
    }

    /// `perm("select_final_grade")` convenience for `permits_moderation?`.
    pub fn permits_moderation(&self, a: &Assignment, user: Option<UserId>) -> bool {
        let Some(u) = user else {
            return false;
        };
        a.final_grader_id == Some(u)
            || self.cw_account_membership_allows(
                self.course(a.course_id),
                Some(u),
                Some(perm("select_final_grade")),
            )
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum OverrideTarget {
    Assignment(i64),
    DiscussionTopic(i64),
    Item(AvailabilityItem),
}
