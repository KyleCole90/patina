//! Shared MasterCourses (Blueprint Course) restriction, locking, and
//! downstream-change tracking logic ported from `app/models/master_courses/*`.

use std::collections::{HashMap, HashSet};

use canvas_core::yaml::{self, Value as YamlVal};
use chrono::NaiveDateTime;
use sqlx::PgPool;

/// `MasterCourses::MIGRATION_ID_PREFIX`
pub const MIGRATION_ID_PREFIX: &str = "mastercourse_";

/// `MasterCourses::LOCK_TYPES`
pub const LOCK_TYPES: &[&str] = &[
    "content",
    "settings",
    "points",
    "due_dates",
    "availability_dates",
    "state",
];

/// `MasterCourses::RESTRICTED_OBJECT_TYPES`
pub const RESTRICTED_OBJECT_TYPES: &[&str] = &[
    "Assignment",
    "Attachment",
    "DiscussionTopic",
    "Quizzes::Quiz",
    "WikiPage",
    "CoursePace",
];

/// `MasterCourses::Restrictor#is_child_content?`
pub fn is_child_content(migration_id: Option<&str>) -> bool {
    migration_id.is_some_and(|m| m.starts_with(MIGRATION_ID_PREFIX))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlueprintStatus {
    None,
    Master,
    Child,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LockType {
    Content,
    Settings,
    Points,
    DueDates,
    AvailabilityDates,
    State,
}

impl LockType {
    pub const fn as_str(self) -> &'static str {
        match self {
            LockType::Content => "content",
            LockType::Settings => "settings",
            LockType::Points => "points",
            LockType::DueDates => "due_dates",
            LockType::AvailabilityDates => "availability_dates",
            LockType::State => "state",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "content" => Some(LockType::Content),
            "settings" => Some(LockType::Settings),
            "points" => Some(LockType::Points),
            "due_dates" => Some(LockType::DueDates),
            "availability_dates" => Some(LockType::AvailabilityDates),
            "state" => Some(LockType::State),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditType {
    All,
    Any,
    Only(LockType),
}

/// Models that include `MasterCourses::Restrictor` or `MasterCourses::CollectionRestrictor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestrictedModel {
    Assignment,
    AssignmentGroup,
    Attachment,
    MediaTrack,
    WikiPage,
    DiscussionTopic,
    Quiz,
    QuizGroup,
    QuizQuestion,
    AssessmentQuestionBank,
    AssessmentQuestion,
    ContextModule,
    ContentTag,
    Course,
    CoursePace,
    LearningOutcome,
    LearningOutcomeGroup,
    CalendarEvent,
    ContextExternalTool,
}

const ASSIGNMENT_SETTINGS_COLS: &[&str] = &[
    "assignment_group_id",
    "grading_type",
    "omit_from_final_grade",
    "submission_types",
    "group_category",
    "group_category_id",
    "grade_group_students_individually",
    "peer_reviews",
    "moderated_grading",
    "peer_reviews_due_at",
    "allowed_attempts",
];

const WIKI_PAGE_SETTINGS_COLS: &[&str] = &[
    "editing_roles",
    "url",
    "assignment_group_id",
    "grading_type",
    "omit_from_final_grade",
    "submission_types",
    "group_category",
    "group_category_id",
    "grade_group_students_individually",
    "peer_reviews",
    "moderated_grading",
    "peer_reviews_due_at",
    "allowed_attempts",
];

const DISCUSSION_TOPIC_SETTINGS_COLS: &[&str] = &[
    "require_initial_post",
    "discussion_type",
    "assignment_id",
    "pinned",
    "locked",
    "allow_rating",
    "only_graders_can_rate",
    "sort_by_rating",
    "sort_order",
    "expanded",
    "sort_order_locked",
    "expanded_locked",
    "group_category_id",
    "assignment_group_id",
    "grading_type",
    "omit_from_final_grade",
    "submission_types",
    "group_category",
    "grade_group_students_individually",
    "peer_reviews",
    "moderated_grading",
    "peer_reviews_due_at",
    "allowed_attempts",
];

const QUIZ_SETTINGS_COLS: &[&str] = &[
    "quiz_type",
    "assignment_group_id",
    "shuffle_answers",
    "time_limit",
    "disable_timer_autosubmission",
    "anonymous_submissions",
    "scoring_policy",
    "allowed_attempts",
    "hide_results",
    "one_time_results",
    "show_correct_answers",
    "show_correct_answers_last_attempt",
    "show_correct_answers_at",
    "hide_correct_answers_at",
    "one_question_at_a_time",
    "cant_go_back",
    "access_code",
    "ip_filter",
    "require_lockdown_browser",
    "require_lockdown_browser_for_results",
    "grading_type",
    "omit_from_final_grade",
    "submission_types",
    "group_category",
    "group_category_id",
    "grade_group_students_individually",
    "peer_reviews",
    "moderated_grading",
    "peer_reviews_due_at",
];

impl RestrictedModel {
    /// Exact `restricted_column_settings` registration order from each Rails model.
    pub const fn restricted_column_settings(self) -> &'static [(LockType, &'static [&'static str])] {
        match self {
            RestrictedModel::Assignment => &[
                (LockType::Content, &["title", "description"]),
                (LockType::Settings, ASSIGNMENT_SETTINGS_COLS),
                (LockType::DueDates, &["due_at"]),
                (LockType::AvailabilityDates, &["lock_at", "unlock_at"]),
                (LockType::Points, &["points_possible"]),
                (LockType::State, &["workflow_state"]),
            ],
            RestrictedModel::AssignmentGroup => &[
                (LockType::Content, &["group_weight", "rules"]),
            ],
            RestrictedModel::Attachment => &[
                (LockType::Content, &["display_name", "uploaded_data", "media_track_content"]),
                (LockType::Settings, &["folder_id", "locked", "lock_at", "unlock_at", "usage_rights_id"]),
                (LockType::State, &["locked", "file_state"]),
            ],
            RestrictedModel::MediaTrack => &[
                (LockType::Content, &["attachment_id", "content", "locale", "media_object_id", "webvtt_content", "external_id"]),
            ],
            RestrictedModel::WikiPage => &[
                (LockType::Content, &["body", "title"]),
                (LockType::Settings, WIKI_PAGE_SETTINGS_COLS),
                (LockType::DueDates, &["due_at"]),
                (LockType::AvailabilityDates, &["lock_at", "unlock_at", "publish_at"]),
                (LockType::Points, &["points_possible"]),
                (LockType::State, &["workflow_state"]),
            ],
            RestrictedModel::DiscussionTopic => &[
                (LockType::Content, &["title", "message"]),
                (LockType::Settings, DISCUSSION_TOPIC_SETTINGS_COLS),
                (LockType::State, &["workflow_state"]),
                (LockType::AvailabilityDates, &["unlock_at", "delayed_post_at", "lock_at"]),
                (LockType::DueDates, &["due_at"]),
                (LockType::Points, &["points_possible"]),
            ],
            RestrictedModel::Quiz => &[
                (LockType::Content, &["title", "description"]),
                (LockType::Settings, QUIZ_SETTINGS_COLS),
                (LockType::DueDates, &["due_at"]),
                (LockType::AvailabilityDates, &["lock_at", "unlock_at"]),
                (LockType::Points, &["points_possible"]),
                (LockType::State, &["workflow_state"]),
            ],
            RestrictedModel::QuizGroup => &[
                (LockType::Points, &["pick_count", "question_points"]),
                (LockType::Content, &["name", "pick_count"]),
            ],
            RestrictedModel::QuizQuestion => &[
                (LockType::Content, &["question_data", "position", "quiz_group_id", "workflow_state"]),
            ],
            RestrictedModel::AssessmentQuestionBank => &[
                (LockType::Content, &["title"]),
            ],
            RestrictedModel::AssessmentQuestion => &[
                (LockType::Content, &["name", "question_data"]),
            ],
            RestrictedModel::ContextModule => &[
                (LockType::State, &["workflow_state"]),
                (LockType::Settings, &["prerequisites", "completion_requirements", "requirement_count", "require_sequential_progress"]),
            ],
            RestrictedModel::ContentTag => &[
                (LockType::State, &["workflow_state"]),
                (LockType::Content, &["content_id", "url", "new_tab"]),
            ],
            RestrictedModel::Course => &[
                (LockType::Content, &["syllabus_body"]),
            ],
            RestrictedModel::CoursePace => &[
                (LockType::Content, &["duration"]),
                (LockType::State, &["workflow_state"]),
                (LockType::Settings, &["exclude_weekends", "selected_days_to_skip", "hard_end_dates"]),
            ],
            RestrictedModel::LearningOutcome => &[
                (LockType::State, &["workflow_state"]),
            ],
            RestrictedModel::LearningOutcomeGroup => &[
                (LockType::State, &["workflow_state"]),
            ],
            RestrictedModel::CalendarEvent => &[
                (LockType::Content, &["title", "description"]),
                (LockType::Settings, &["location_name", "location_address", "start_at", "end_at", "all_day", "all_day_date", "series_uuid", "rrule"]),
            ],
            RestrictedModel::ContextExternalTool => &[
                (LockType::Content, &["name", "description"]),
                (LockType::Settings, &["consumer_key", "shared_secret", "url", "domain", "settings"]),
            ],
        }
    }

    pub const fn content_type_name(self) -> &'static str {
        match self {
            RestrictedModel::Assignment => "Assignment",
            RestrictedModel::AssignmentGroup => "AssignmentGroup",
            RestrictedModel::Attachment => "Attachment",
            RestrictedModel::MediaTrack => "MediaTrack",
            RestrictedModel::WikiPage => "WikiPage",
            RestrictedModel::DiscussionTopic => "DiscussionTopic",
            RestrictedModel::Quiz => "Quizzes::Quiz",
            RestrictedModel::QuizGroup => "Quizzes::QuizGroup",
            RestrictedModel::QuizQuestion => "Quizzes::QuizQuestion",
            RestrictedModel::AssessmentQuestionBank => "AssessmentQuestionBank",
            RestrictedModel::AssessmentQuestion => "AssessmentQuestion",
            RestrictedModel::ContextModule => "ContextModule",
            RestrictedModel::ContentTag => "ContentTag",
            RestrictedModel::Course => "Course",
            RestrictedModel::CoursePace => "CoursePace",
            RestrictedModel::LearningOutcome => "LearningOutcome",
            RestrictedModel::LearningOutcomeGroup => "LearningOutcomeGroup",
            RestrictedModel::CalendarEvent => "CalendarEvent",
            RestrictedModel::ContextExternalTool => "ContextExternalTool",
        }
    }

    pub const fn state_column(self) -> &'static str {
        match self {
            RestrictedModel::Attachment => "file_state",
            _ => "workflow_state",
        }
    }

    /// `MasterCourses::CollectionRestrictor::ClassMethods#pseudocolumn_for_type`
    pub fn pseudocolumn_for_type(self, lock_type: LockType) -> Option<String> {
        let table = match self {
            RestrictedModel::MediaTrack => "media_tracks",
            RestrictedModel::QuizGroup => "quiz_groups",
            RestrictedModel::QuizQuestion => "quiz_questions",
            RestrictedModel::AssessmentQuestion => "assessment_questions",
            _ => return None,
        };
        Some(format!("{table}_{}", lock_type.as_str()))
    }
}

/// Scalar value stored inside a serialized restrictions hash (`serialize :restrictions, type: Hash`).
#[derive(Debug, Clone, PartialEq)]
pub enum RestrictionVal {
    Nil,
    Bool(bool),
    Int(i64),
    Str(String),
}

impl RestrictionVal {
    /// Ruby truthiness: everything except `nil` and `false`.
    pub fn is_truthy(&self) -> bool {
        !matches!(self, RestrictionVal::Nil | RestrictionVal::Bool(false))
    }

    pub fn to_yaml(&self) -> YamlVal {
        match self {
            RestrictionVal::Nil => YamlVal::Nil,
            RestrictionVal::Bool(b) => YamlVal::Bool(*b),
            RestrictionVal::Int(i) => YamlVal::Int(*i),
            RestrictionVal::Str(s) => YamlVal::Str(s.clone()),
        }
    }
}

/// Deserialized `restrictions` or `default_restrictions` hash, preserving Ruby key order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Restrictions {
    pub entries: Vec<(String, RestrictionVal)>,
}

impl Restrictions {
    pub fn empty() -> Self {
        Self { entries: Vec::new() }
    }

    pub fn from_bools(pairs: Vec<(String, bool)>) -> Self {
        Self {
            entries: pairs
                .into_iter()
                .map(|(k, v)| (k, RestrictionVal::Bool(v)))
                .collect(),
        }
    }

    /// Parse serialized Ruby YAML `restrictions` / `default_restrictions`.
    pub fn parse_yaml(raw: Option<&str>) -> Result<Self, &'static str> {
        let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
            return Ok(Self::empty());
        };
        let val = yaml::decode(text).map_err(|_| "invalid restrictions yaml")?;
        Self::from_yaml_value(val)
    }

    /// Parse or return empty when NULL/blank/unparseable.
    pub fn parse_or_empty(raw: Option<&str>) -> Self {
        Self::parse_yaml(raw).unwrap_or_default()
    }

    pub fn from_yaml_value(val: YamlVal) -> Result<Self, &'static str> {
        match val {
            YamlVal::Nil => Ok(Self::empty()),
            YamlVal::Hash(pairs) | YamlVal::HashWithIndifferentAccess(pairs) => {
                let mut entries = Vec::with_capacity(pairs.len());
                for (k, v) in pairs {
                    let key = match k {
                        YamlVal::Symbol(s) | YamlVal::Str(s) => s,
                        YamlVal::Int(i) => i.to_string(),
                        YamlVal::Bool(b) => b.to_string(),
                        _ => return Err("non-scalar restriction key"),
                    };
                    let rv = match v {
                        YamlVal::Nil => RestrictionVal::Nil,
                        YamlVal::Bool(b) => RestrictionVal::Bool(b),
                        YamlVal::Int(i) => RestrictionVal::Int(i),
                        YamlVal::Str(s) | YamlVal::Symbol(s) => RestrictionVal::Str(s),
                        _ => return Err("non-scalar restriction value"),
                    };
                    entries.push((key, rv));
                }
                Ok(Self { entries })
            }
            _ => Err("restrictions yaml is not a hash"),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: &str) -> Option<&RestrictionVal> {
        self.entries
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    pub fn is_key_truthy(&self, key: &str) -> bool {
        self.get(key).is_some_and(RestrictionVal::is_truthy)
    }

    pub fn is_locked(&self, lt: LockType) -> bool {
        self.is_key_truthy(lt.as_str())
    }

    pub fn has_all(&self) -> bool {
        self.is_key_truthy("all")
    }

    /// True if any value in the hash is Ruby-truthy (used for master content & folder locking).
    pub fn any_truthy(&self) -> bool {
        self.entries.iter().any(|(_, v)| v.is_truthy())
    }

    /// Exact port of `MasterCourses::Restrictor::CommonMethods#editing_restricted?`
    /// (caller must already know `is_child_content?` is true).
    pub fn editing_restricted(&self, model: RestrictedModel, edit_type: EditType) -> bool {
        if self.is_empty() {
            return false;
        }
        if self.has_all() {
            return true;
        }
        let settings = model.restricted_column_settings();
        match edit_type {
            EditType::All => settings.iter().all(|(lt, _)| self.is_locked(*lt)),
            EditType::Any => settings.iter().any(|(lt, _)| self.is_locked(*lt)),
            EditType::Only(lt) => self.is_locked(lt),
        }
    }

    /// Exact port of `MasterCourses::Restrictor::CommonMethods#check_for_restricted_column_changes`.
    /// Returns the locked column names in Rails' exact iteration order:
    /// for each `(type, columns)` in `restricted_column_settings`, `changed_cols & columns`
    /// (preserving `changed_cols` order within each type, matching Ruby `Array#&`).
    pub fn locked_columns_for_changes(&self, model: RestrictedModel, changed_cols: &[&str]) -> Vec<String> {
        let mut locked = Vec::new();
        for (lt, cols) in model.restricted_column_settings() {
            if !self.is_locked(*lt) {
                continue;
            }
            let mut matched = Vec::new();
            for &ch in changed_cols {
                if cols.contains(&ch) && !matched.contains(&ch) {
                    matched.push(ch);
                }
            }
            locked.extend(matched.into_iter().map(str::to_string));
        }
        locked
    }

    /// Exact ActiveRecord `:base` error string if any changed column is locked.
    pub fn locked_error_message(&self, model: RestrictedModel, changed_cols: &[&str]) -> Option<String> {
        let locked = self.locked_columns_for_changes(model, changed_cols);
        if locked.is_empty() {
            None
        } else {
            Some(format!(
                "cannot change column(s): {} - locked by Master Course",
                locked.join(", ")
            ))
        }
    }

    /// Check if `self` tightens any lock compared to `previous` (a key is truthy now and was not truthy before).
    pub fn tightens_over(&self, previous: &Restrictions) -> bool {
        self.entries
            .iter()
            .any(|(k, v)| v.is_truthy() && !previous.is_key_truthy(k))
    }

    pub fn same_as(&self, other: &Restrictions) -> bool {
        self.entries.len() == other.entries.len()
            && self.entries.iter().all(|(k, v)| other.get(k) == Some(v))
    }

    /// Serialize as Ruby YAML hash with symbol keys (`serialize :restrictions, type: Hash`).
    pub fn to_yaml_val(&self) -> YamlVal {
        YamlVal::Hash(
            self.entries
                .iter()
                .map(|(k, v)| (YamlVal::Symbol(k.clone()), v.to_yaml()))
                .collect(),
        )
    }

    pub fn to_yaml_string(&self) -> String {
        yaml::encode(&self.to_yaml_val())
    }
}

/// Parse `default_restrictions_by_type` YAML hash: `{ "Assignment" => { :content => true }, ... }`.
pub fn parse_restrictions_by_type(raw: Option<&str>) -> Result<Vec<(String, Restrictions)>, &'static str> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let val = yaml::decode(text).map_err(|_| "invalid default_restrictions_by_type yaml")?;
    match val {
        YamlVal::Nil => Ok(Vec::new()),
        YamlVal::Hash(pairs) | YamlVal::HashWithIndifferentAccess(pairs) => {
            let mut out = Vec::with_capacity(pairs.len());
            for (k, v) in pairs {
                let type_name = match k {
                    YamlVal::Str(s) | YamlVal::Symbol(s) => s,
                    _ => return Err("non-string type key in default_restrictions_by_type"),
                };
                let r = Restrictions::from_yaml_value(v)?;
                out.push((type_name, r));
            }
            Ok(out)
        }
        _ => Err("default_restrictions_by_type yaml is not a hash"),
    }
}

/// Parse `master_courses_child_content_tags.downstream_changes` (`serialize :downstream_changes, type: Array`).
pub fn parse_downstream_changes(raw: Option<&str>) -> Vec<String> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    match yaml::decode(text) {
        Ok(YamlVal::Array(items)) => items
            .into_iter()
            .filter_map(|v| match v {
                YamlVal::Str(s) | YamlVal::Symbol(s) => Some(s),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Compute updated `downstream_changes` array for `MasterCourses::Restrictor#mark_downstream_changes`.
/// Returns `Some(updated)` only if at least one new entry was added.
pub fn merge_downstream_changes(
    existing: &[String],
    model: RestrictedModel,
    changed_cols: &[&str],
    deleted: bool,
) -> Option<Vec<String>> {
    let all_restricted: Vec<&str> = model
        .restricted_column_settings()
        .iter()
        .flat_map(|(_, cols)| cols.iter().copied())
        .collect();
    let mut tracked: Vec<String> = Vec::new();
    for &c in changed_cols {
        if all_restricted.contains(&c) && !tracked.iter().any(|x| x == c) {
            tracked.push(c.to_string());
        }
    }
    if deleted {
        let state_col = model.state_column();
        tracked.retain(|c| c != state_col);
        if !tracked.iter().any(|c| c == "manually_deleted") {
            tracked.push("manually_deleted".to_string());
        }
    }
    merge_raw_downstream_entries(existing, &tracked)
}

/// Compute updated `downstream_changes` for `MasterCourses::CollectionRestrictor#mark_downstream_changes`
/// or `mark_downstream_create_destroy`.
pub fn merge_collection_downstream_changes(
    existing: &[String],
    child_model: RestrictedModel,
    changed_cols: &[&str],
    is_create_or_destroy: bool,
) -> Option<Vec<String>> {
    let mut tracked = Vec::new();
    for (lt, cols) in child_model.restricted_column_settings() {
        let hit = is_create_or_destroy || changed_cols.iter().any(|c| cols.contains(c));
        if hit {
            if let Some(pseudo) = child_model.pseudocolumn_for_type(*lt) {
                if !tracked.contains(&pseudo) {
                    tracked.push(pseudo);
                }
            }
        }
    }
    merge_raw_downstream_entries(existing, &tracked)
}

pub fn merge_raw_downstream_entries(existing: &[String], entries: &[String]) -> Option<Vec<String>> {
    let new_entries: Vec<String> = entries
        .iter()
        .filter(|e| !existing.iter().any(|x| x == *e))
        .cloned()
        .collect();
    if new_entries.is_empty() {
        return None;
    }
    let mut out = existing.to_vec();
    out.extend(new_entries);
    Some(out)
}

pub fn encode_downstream_changes(cols: &[String]) -> String {
    yaml::encode(&YamlVal::Array(
        cols.iter().cloned().map(YamlVal::Str).collect(),
    ))
}

/// Active row from `master_courses_master_templates`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MasterTemplateRow {
    pub id: i64,
    pub course_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub full_course: Option<bool>,
    pub default_restrictions: Option<String>,
    pub default_restrictions_by_type: Option<String>,
    pub use_default_restrictions_by_type: bool,
}

impl MasterTemplateRow {
    /// `MasterCourses::MasterTemplate#default_restrictions_for(object)`
    pub fn default_restrictions_for(&self, content_type: &str) -> Restrictions {
        if self.use_default_restrictions_by_type {
            let by_type = parse_restrictions_by_type(self.default_restrictions_by_type.as_deref())
                .unwrap_or_default();
            by_type
                .into_iter()
                .find(|(t, _)| t == content_type)
                .map(|(_, r)| r)
                .unwrap_or_default()
        } else {
            Restrictions::parse_or_empty(self.default_restrictions.as_deref())
        }
    }
}

/// `MasterTemplate.is_master_course?` then `ChildSubscription.is_child_course?`.
pub async fn course_blueprint_status(
    pool: &PgPool,
    course_id: i64,
) -> Result<BlueprintStatus, sqlx::Error> {
    let (is_master, is_child): (bool, bool) = sqlx::query_as(
        "SELECT
           EXISTS (SELECT 1 FROM public.master_courses_master_templates WHERE course_id = $1 AND workflow_state = 'active'),
           EXISTS (SELECT 1 FROM public.master_courses_child_subscriptions WHERE child_course_id = $1 AND workflow_state = 'active')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(if is_master {
        BlueprintStatus::Master
    } else if is_child {
        BlueprintStatus::Child
    } else {
        BlueprintStatus::None
    })
}

/// `MasterCourses::MasterTemplate.full_template_for(course)`
pub async fn full_template_for(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<MasterTemplateRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, root_account_id, workflow_state, full_course,
                default_restrictions, default_restrictions_by_type,
                COALESCE(use_default_restrictions_by_type, false) AS use_default_restrictions_by_type
         FROM public.master_courses_master_templates
         WHERE course_id = $1 AND workflow_state = 'active' AND full_course = true
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `MasterCourses::MasterContentTag.where(migration_id:).pick(:restrictions)`
pub async fn child_content_restrictions(
    pool: &PgPool,
    migration_id: Option<&str>,
) -> Result<Restrictions, sqlx::Error> {
    let Some(mid) = migration_id.filter(|m| m.starts_with(MIGRATION_ID_PREFIX)) else {
        return Ok(Restrictions::empty());
    };
    let raw: Option<Option<String>> = sqlx::query_scalar(
        "SELECT restrictions FROM public.master_courses_master_content_tags
         WHERE migration_id = $1
         LIMIT 1",
    )
    .bind(mid)
    .fetch_optional(pool)
    .await?;
    Ok(Restrictions::parse_or_empty(raw.flatten().as_deref()))
}

/// Batch lookup of child restrictions by `migration_id`.
pub async fn child_content_restrictions_batch(
    pool: &PgPool,
    migration_ids: &[String],
) -> Result<HashMap<String, Restrictions>, sqlx::Error> {
    let mids: Vec<String> = migration_ids
        .iter()
        .filter(|m| m.starts_with(MIGRATION_ID_PREFIX))
        .cloned()
        .collect();
    if mids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT migration_id, restrictions
         FROM public.master_courses_master_content_tags
         WHERE migration_id = ANY($1)",
    )
    .bind(&mids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(m, r)| (m, Restrictions::parse_or_empty(r.as_deref())))
        .collect())
}

/// Lookup master content tag restrictions by `(master_template_id, content_type, content_id)`.
pub async fn master_content_tag_restrictions_by_content(
    pool: &PgPool,
    template_id: i64,
    content_type: &str,
    content_ids: &[i64],
) -> Result<HashMap<i64, Restrictions>, sqlx::Error> {
    if content_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT content_id, restrictions
         FROM public.master_courses_master_content_tags
         WHERE master_template_id = $1 AND content_type = $2 AND content_id = ANY($3)",
    )
    .bind(template_id)
    .bind(content_type)
    .bind(content_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, r)| (id, Restrictions::parse_or_empty(r.as_deref())))
        .collect())
}

/// Lookup master content tag restrictions by `(master_template_id, migration_id)`.
pub async fn master_content_tag_restrictions_by_migration(
    pool: &PgPool,
    template_id: i64,
    migration_ids: &[String],
) -> Result<HashMap<String, Restrictions>, sqlx::Error> {
    if migration_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT migration_id, restrictions
         FROM public.master_courses_master_content_tags
         WHERE master_template_id = $1 AND migration_id = ANY($2)",
    )
    .bind(template_id)
    .bind(migration_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(m, r)| (m, Restrictions::parse_or_empty(r.as_deref())))
        .collect())
}

/// `MasterCourses::FolderHelper.locked_folder_ids_for_course`
pub async fn locked_folder_ids_for_course(
    pool: &PgPool,
    course_id: i64,
) -> Result<HashSet<i64>, sqlx::Error> {
    let pairs: Vec<(Option<i64>, Option<String>)> = sqlx::query_as(
        "SELECT DISTINCT a.folder_id, mct.restrictions
         FROM public.attachments a
         INNER JOIN public.master_courses_master_content_tags mct
           ON a.migration_id = mct.migration_id
         WHERE a.context_type = 'Course'
           AND a.context_id = $1
           AND a.file_state <> 'deleted'
           AND a.migration_id IS NOT NULL
           AND a.migration_id LIKE 'mastercourse_%'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let mut locked: Vec<i64> = Vec::new();
    for (folder_id, raw) in pairs {
        if let Some(fid) = folder_id {
            // Rails: `locked_folder_ids << folder_id if restrictions.present?`
            // In Ruby, a non-empty Hash (even `{ content: false }`) is `.present?`!
            if !Restrictions::parse_or_empty(raw.as_deref()).is_empty() {
                locked.push(fid);
            }
        }
    }
    if locked.is_empty() {
        return Ok(HashSet::new());
    }
    locked.sort_unstable();
    locked.dedup();
    let all_ids: Vec<i64> = sqlx::query_scalar(
        "WITH RECURSIVE t AS (
           SELECT id, parent_folder_id FROM public.folders WHERE id = ANY($1)
           UNION
           SELECT f.id, f.parent_folder_id FROM public.folders f INNER JOIN t ON f.id = t.parent_folder_id
         )
         SELECT DISTINCT id FROM t",
    )
    .bind(&locked)
    .fetch_all(pool)
    .await?;
    Ok(all_ids.into_iter().collect())
}

/// `Attachment#migration_id` lookup by id.
pub async fn attachment_migration_id(
    pool: &PgPool,
    attachment_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<Option<String>> =
        sqlx::query_scalar("SELECT migration_id FROM public.attachments WHERE id = $1")
            .bind(attachment_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.flatten())
}

/// `AttachmentHelper#attachment_locked?`:
/// looks up `ChildContentTag` for `("Attachment", attachment_id)`, then `MasterContentTag`
/// by `migration_id`, and checks `restrictions[:content] || restrictions[:all]`.
pub async fn attachment_locked_for_preview(
    pool: &PgPool,
    attachment_id: i64,
) -> Result<bool, sqlx::Error> {
    let raw: Option<Option<String>> = sqlx::query_scalar(
        "SELECT mct.restrictions
         FROM public.master_courses_child_content_tags cct
         INNER JOIN public.master_courses_master_content_tags mct
           ON mct.migration_id = cct.migration_id
         WHERE cct.content_type = 'Attachment' AND cct.content_id = $1
         ORDER BY cct.id ASC, mct.id ASC
         LIMIT 1",
    )
    .bind(attachment_id)
    .fetch_optional(pool)
    .await?;
    let Some(r_raw) = raw else {
        return Ok(false);
    };
    let r = Restrictions::parse_or_empty(r_raw.as_deref());
    Ok(r.is_locked(LockType::Content) || r.has_all())
}

/// Find non-deleted blueprint child attachments inside a folder subtree (for `Folder#destroy`).
pub async fn folder_tree_child_attachment_ids(
    pool: &PgPool,
    folder_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE tree AS (
           SELECT id FROM public.folders WHERE id = $1 AND workflow_state <> 'deleted'
           UNION
           SELECT f.id FROM public.folders f
           INNER JOIN tree t ON f.parent_folder_id = t.id
           WHERE f.workflow_state <> 'deleted'
         )
         SELECT a.id FROM public.attachments a
         INNER JOIN tree t ON a.folder_id = t.id
         WHERE a.file_state <> 'deleted'
           AND a.migration_id IS NOT NULL
           AND a.migration_id LIKE 'mastercourse_%'
         ORDER BY a.id ASC",
    )
    .bind(folder_id)
    .fetch_all(pool)
    .await
}

/// Look up `migration_id` for any `MasterCourses::Restrictor` content object.
pub async fn content_migration_id(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let table = match content_type {
        "Assignment" => "assignments",
        "AssignmentGroup" => "assignment_groups",
        "Attachment" => "attachments",
        "DiscussionTopic" | "Announcement" => "discussion_topics",
        "Quizzes::Quiz" => "quizzes",
        "WikiPage" => "wiki_pages",
        "ContextExternalTool" => "context_external_tools",
        "AssessmentQuestionBank" => "assessment_question_banks",
        "ContextModule" => "context_modules",
        "ContentTag" => "content_tags",
        "CoursePace" => "course_paces",
        "LearningOutcome" => "learning_outcomes",
        "LearningOutcomeGroup" => "learning_outcome_groups",
        "CalendarEvent" => "calendar_events",
        _ => return Ok(None),
    };
    let sql = format!("SELECT migration_id FROM public.{table} WHERE id = $1");
    let row: Option<Option<String>> = sqlx::query_scalar(&sql)
        .bind(content_id)
        .fetch_optional(pool)
        .await?;
    Ok(row.flatten())
}

/// `MasterCourses::Restrictor#mark_downstream_changes(explicit_columns)` — appends
/// `entries` directly without filtering by `restricted_column_settings` (used by
/// `Attachment.batch_destroy`, `CoursePaceModuleItem`, and `reorder_assignments`).
pub async fn mark_downstream_raw(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
    entries: &[&str],
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    if entries.is_empty() {
        return Ok(false);
    }
    let mut scope = crate::shards::WriteScope::for_parent(pool, content_id).await?;
    let row: Option<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, downstream_changes
         FROM master_courses_child_content_tags
         WHERE content_type = $1 AND content_id = $2
         ORDER BY id ASC
         LIMIT 1
         FOR UPDATE",
    )
    .bind(content_type)
    .bind(scope.stored(content_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;

    let Some((tag_id, raw_dc)) = row else {
        scope.tx.commit().await?;
        return Ok(false);
    };
    let existing = parse_downstream_changes(raw_dc.as_deref());
    let owned: Vec<String> = entries.iter().map(|s| (*s).to_string()).collect();
    let Some(updated) = merge_raw_downstream_entries(&existing, &owned) else {
        scope.tx.commit().await?;
        return Ok(false);
    };
    let encoded = encode_downstream_changes(&updated);
    sqlx::query(
        "UPDATE master_courses_child_content_tags
         SET downstream_changes = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(tag_id)
    .bind(&encoded)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(true)
}

/// Batch variant of `mark_downstream_raw` for multiple content ids of the same type.
pub async fn mark_downstream_raw_batch(
    pool: &PgPool,
    content_type: &str,
    content_ids: &[i64],
    entries: &[&str],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    for &cid in content_ids {
        mark_downstream_raw(pool, content_type, cid, entries, now).await?;
    }
    Ok(())
}

/// `AbstractAssignment#submittable_object` for `Restrictor#mark_downstream_changes`.
pub async fn find_assignment_submittable(
    pool: &PgPool,
    assignment_id: i64,
    submission_types: Option<&str>,
) -> Result<Option<(&'static str, i64)>, sqlx::Error> {
    match submission_types {
        Some("online_quiz") => {
            let id: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM public.quizzes WHERE assignment_id = $1 ORDER BY id ASC LIMIT 1",
            )
            .bind(assignment_id)
            .fetch_optional(pool)
            .await?;
            Ok(id.map(|i| ("Quizzes::Quiz", i)))
        }
        Some("discussion_topic") => {
            let id: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM public.discussion_topics WHERE assignment_id = $1 ORDER BY id ASC LIMIT 1",
            )
            .bind(assignment_id)
            .fetch_optional(pool)
            .await?;
            Ok(id.map(|i| ("DiscussionTopic", i)))
        }
        Some("wiki_page") => {
            let id: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM public.wiki_pages WHERE assignment_id = $1 ORDER BY id ASC LIMIT 1",
            )
            .bind(assignment_id)
            .fetch_optional(pool)
            .await?;
            Ok(id.map(|i| ("WikiPage", i)))
        }
        _ => Ok(None),
    }
}

/// `MasterCourses::Restrictor#mark_downstream_changes`
/// Locks the `ChildContentTag` row in a transaction and appends any newly changed restricted columns.
pub async fn mark_downstream_changes(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
    model: RestrictedModel,
    changed_cols: &[&str],
    deleted: bool,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, content_id).await?;
    let row: Option<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, downstream_changes
         FROM master_courses_child_content_tags
         WHERE content_type = $1 AND content_id = $2
         ORDER BY id ASC
         LIMIT 1
         FOR UPDATE",
    )
    .bind(content_type)
    .bind(scope.stored(content_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;

    let Some((tag_id, raw_dc)) = row else {
        scope.tx.commit().await?;
        return Ok(false);
    };
    let existing = parse_downstream_changes(raw_dc.as_deref());
    let Some(updated) = merge_downstream_changes(&existing, model, changed_cols, deleted) else {
        scope.tx.commit().await?;
        return Ok(false);
    };
    let encoded = encode_downstream_changes(&updated);
    sqlx::query(
        "UPDATE master_courses_child_content_tags
         SET downstream_changes = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(tag_id)
    .bind(&encoded)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(true)
}

/// `MasterCourses::CollectionRestrictor#mark_downstream_changes` / `mark_downstream_create_destroy`.
pub async fn mark_collection_downstream_changes(
    pool: &PgPool,
    owner_content_type: &str,
    owner_content_id: i64,
    child_model: RestrictedModel,
    changed_cols: &[&str],
    is_create_or_destroy: bool,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, owner_content_id).await?;
    let row: Option<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, downstream_changes
         FROM master_courses_child_content_tags
         WHERE content_type = $1 AND content_id = $2
         ORDER BY id ASC
         LIMIT 1
         FOR UPDATE",
    )
    .bind(owner_content_type)
    .bind(scope.stored(owner_content_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;

    let Some((tag_id, raw_dc)) = row else {
        scope.tx.commit().await?;
        return Ok(false);
    };
    let existing = parse_downstream_changes(raw_dc.as_deref());
    let Some(updated) = merge_collection_downstream_changes(
        &existing,
        child_model,
        changed_cols,
        is_create_or_destroy,
    ) else {
        scope.tx.commit().await?;
        return Ok(false);
    };
    let encoded = encode_downstream_changes(&updated);
    sqlx::query(
        "UPDATE master_courses_child_content_tags
         SET downstream_changes = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(tag_id)
    .bind(&encoded)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(true)
}

/// `MasterCourses::MasterTemplate#sync_default_restrictions` + `touch_all_content_for_tags`.
pub async fn sync_default_restrictions(
    pool: &PgPool,
    template_id: i64,
    use_by_type: bool,
    use_by_type_changed: bool,
    old_default: &Restrictions,
    new_default: &Restrictions,
    default_changed: bool,
    old_by_type: &[(String, Restrictions)],
    new_by_type: &[(String, Restrictions)],
    by_type_changed: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if use_by_type {
        if use_by_type_changed || by_type_changed {
            for &ct in RESTRICTED_OBJECT_TYPES {
                let empty = Restrictions::empty();
                let new_r = new_by_type
                    .iter()
                    .find(|(t, _)| t == ct)
                    .map(|(_, r)| r)
                    .unwrap_or(&empty);
                let new_yaml = new_r.to_yaml_string();
                let res = { let mut scope = crate::shards::WriteScope::for_parent(pool, template_id).await?; let __r = sqlx::query(
                    "UPDATE master_courses_master_content_tags
                     SET restrictions = $3
                     WHERE master_template_id = $1 AND use_default_restrictions = true AND content_type = $2",
                )
                .bind(scope.stored(template_id)?)
                .bind(ct)
                .bind(&new_yaml)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
                if res.rows_affected() == 0 {
                    continue;
                }
                let old_r = old_by_type
                    .iter()
                    .find(|(t, _)| t == ct)
                    .map(|(_, r)| r)
                    .unwrap_or(&empty);
                if new_r.tightens_over(old_r) {
                    touch_all_content_for_tags(pool, template_id, Some(ct), now).await?;
                }
            }
        }
    } else if default_changed {
        let new_yaml = new_default.to_yaml_string();
        let res = { let mut scope = crate::shards::WriteScope::for_parent(pool, template_id).await?; let __r = sqlx::query(
            "UPDATE master_courses_master_content_tags
             SET restrictions = $2
             WHERE master_template_id = $1 AND use_default_restrictions = true",
        )
        .bind(scope.stored(template_id)?)
        .bind(&new_yaml)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        if res.rows_affected() > 0 && new_default.tightens_over(old_default) {
            touch_all_content_for_tags(pool, template_id, None, now).await?;
        }
    }
    Ok(())
}

/// `MasterCourses::MasterTemplate#touch_all_content_for_tags`
pub async fn touch_all_content_for_tags(
    pool: &PgPool,
    template_id: i64,
    only_content_type: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, template_id).await?;
    let types: Vec<String> = match only_content_type {
        Some(ct) => vec![ct.to_string()],
        None => {
            sqlx::query_scalar(
                "SELECT DISTINCT content_type
                 FROM master_courses_master_content_tags
                 WHERE master_template_id = $1 AND use_default_restrictions = true",
            )
            .bind(scope.stored(template_id)?)
            .fetch_all(&mut *scope.tx)
            .await?
        }
    };
    for ct in types {
        let table = match ct.as_str() {
            "AssessmentQuestionBank" => "assessment_question_banks",
            "Assignment" | "SubAssignment" => "assignments",
            "AssignmentGroup" => "assignment_groups",
            "Attachment" => "attachments",
            "CalendarEvent" => "calendar_events",
            "ContextExternalTool" => "context_external_tools",
            "ContextModule" => "context_modules",
            "Course" => "courses",
            "CoursePace" => "course_paces",
            "DiscussionTopic" | "Announcement" => "discussion_topics",
            "LearningOutcome" => "learning_outcomes",
            "MediaTrack" => "media_tracks",
            "Quizzes::Quiz" => "quizzes",
            "Rubric" => "rubrics",
            "WikiPage" => "wiki_pages",
            _ => continue,
        };
        let sql = format!(
            "UPDATE {table}
             SET updated_at = $3
             WHERE id IN (
               SELECT content_id FROM master_courses_master_content_tags
               WHERE master_template_id = $1 AND use_default_restrictions = true AND content_type = $2
             )"
        );
        sqlx::query(&sql)
            .bind(scope.stored(template_id)?)
            .bind(&ct)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// Ruby `Shard.default.id.to_s`: `"default"` when unsharded (no `switchman_shards` row),
/// else the numeric shard id.
pub async fn default_shard_label(pool: &PgPool) -> Result<String, sqlx::Error> {
    let id = crate::default_shard_id(pool).await?;
    Ok(if id > 0 { id.to_string() } else { "default".to_string() })
}

/// Removes `:syllabus_master_template_id` from `courses.settings` YAML if present.
/// Returns `true` if the key was present and cleared.
pub async fn clear_syllabus_master_template_id(
    pool: &PgPool,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let raw: Option<Option<String>> = sqlx::query_scalar(
        "SELECT settings FROM public.courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let Some(Some(yaml_str)) = raw else {
        return Ok(false);
    };
    let Ok(val) = yaml::decode(&yaml_str) else {
        return Ok(false);
    };
    let mut entries = match val {
        yaml::Value::Hash(e) | yaml::Value::HashWithIndifferentAccess(e) => e,
        _ => return Ok(false),
    };
    let before = entries.len();
    entries.retain(|(k, _)| {
        !matches!(k, yaml::Value::Symbol(s) | yaml::Value::Str(s) if s == "syllabus_master_template_id")
    });
    if entries.len() == before {
        return Ok(false);
    }
    let encoded = if entries.is_empty() {
        None
    } else {
        Some(yaml::encode(&yaml::Value::Hash(entries)))
    };
    { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
        "UPDATE courses SET settings = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(scope.stored(course_id)?)
    .bind(encoded)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    Ok(true)
}

/// `MasterCourses::MasterTemplate#destroy_subscriptions`
/// Soft-deletes active child subscriptions, unlinks syllabus templates, and prepends
/// `deletedsub_<sub_id>_` to migration_ids on child_content_tags and content tables.
pub async fn destroy_subscriptions_for_template(
    pool: &PgPool,
    template_id: i64,
    shard_label: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let subs: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, child_course_id
         FROM public.master_courses_child_subscriptions
         WHERE master_template_id = $1 AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(template_id)
    .fetch_all(pool)
    .await?;

    let mig_like = format!("{MIGRATION_ID_PREFIX}{shard_label}_{template_id}_%");
    for (sub_id, child_course_id) in subs {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, template_id).await?; let __r = sqlx::query(
            "UPDATE master_courses_child_subscriptions
             SET workflow_state = 'deleted', updated_at = $2
             WHERE id = $1",
        )
        .bind(sub_id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };

        // `unlink_syllabus!`: removes `:syllabus_master_template_id` from `courses.settings` YAML
        clear_syllabus_master_template_id(pool, child_course_id, now).await?;

        let deact = format!("deletedsub_{sub_id}_");
        let tags_updated = { let mut scope = crate::shards::WriteScope::for_parent(pool, template_id).await?; let __r = sqlx::query(
            "UPDATE master_courses_child_content_tags
             SET migration_id = $2 || migration_id
             WHERE child_subscription_id = $1
               AND migration_id IS NOT NULL
               AND migration_id LIKE $3",
        )
        .bind(sub_id)
        .bind(&deact)
        .bind(&mig_like)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r }
        .rows_affected();

        if tags_updated > 0 {
            let mut scope = crate::shards::WriteScope::for_parent(pool, child_course_id).await?;
            let local_course_id = scope.stored(child_course_id)?;
            for sql in [
                "UPDATE assignments SET migration_id = $2 || migration_id
                 WHERE context_type = 'Course' AND context_id = $1
                   AND migration_id IS NOT NULL AND migration_id LIKE $3",
                "UPDATE attachments SET migration_id = $2 || migration_id
                 WHERE context_type = 'Course' AND context_id = $1
                   AND migration_id IS NOT NULL AND migration_id LIKE $3",
                "UPDATE context_external_tools SET migration_id = $2 || migration_id
                 WHERE context_type = 'Course' AND context_id = $1
                   AND migration_id IS NOT NULL AND migration_id LIKE $3",
                "UPDATE discussion_topics SET migration_id = $2 || migration_id
                 WHERE context_type = 'Course' AND context_id = $1
                   AND migration_id IS NOT NULL AND migration_id LIKE $3",
                "UPDATE quizzes SET migration_id = $2 || migration_id
                 WHERE context_type = 'Course' AND context_id = $1
                   AND migration_id IS NOT NULL AND migration_id LIKE $3",
                "UPDATE wiki_pages SET migration_id = $2 || migration_id
                 WHERE wiki_id = (SELECT wiki_id FROM courses WHERE id = $1)
                   AND migration_id IS NOT NULL AND migration_id LIKE $3",
            ] {
                sqlx::query(sql)
                    .bind(local_course_id)
                    .bind(&deact)
                    .bind(&mig_like)
                    .execute(&mut *scope.tx)
                    .await?;
            }
            scope.tx.commit().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_restrictions_handles_ruby_yaml_variants() {
        assert!(Restrictions::parse_yaml(None).unwrap().is_empty());
        assert!(Restrictions::parse_yaml(Some("")).unwrap().is_empty());
        assert!(Restrictions::parse_yaml(Some("--- {}\n")).unwrap().is_empty());
        assert!(Restrictions::parse_yaml(Some("---\n")).unwrap().is_empty());

        let r = Restrictions::parse_yaml(Some("---\n:content: true\n:points: false\n")).unwrap();
        assert!(r.is_locked(LockType::Content));
        assert!(!r.is_locked(LockType::Points));
        assert!(!r.is_locked(LockType::DueDates));
        assert!(r.any_truthy());

        let r_false = Restrictions::parse_yaml(Some("---\n:content: false\n")).unwrap();
        assert!(!r_false.is_empty());
        assert!(!r_false.any_truthy());

        let r_hwia = Restrictions::parse_yaml(Some(
            "--- !ruby/hash:ActiveSupport::HashWithIndifferentAccess\ncontent: true\n",
        ))
        .unwrap();
        assert!(r_hwia.is_locked(LockType::Content));
    }

    #[test]
    fn editing_restricted_matches_rails() {
        let empty = Restrictions::empty();
        assert!(!empty.editing_restricted(RestrictedModel::Assignment, EditType::Any));
        assert!(!empty.editing_restricted(RestrictedModel::Assignment, EditType::All));

        let content_only = Restrictions::from_bools(vec![("content".into(), true)]);
        assert!(content_only.editing_restricted(RestrictedModel::Assignment, EditType::Any));
        assert!(!content_only.editing_restricted(RestrictedModel::Assignment, EditType::All));
        assert!(content_only.editing_restricted(RestrictedModel::Assignment, EditType::Only(LockType::Content)));
        assert!(!content_only.editing_restricted(RestrictedModel::Assignment, EditType::Only(LockType::Points)));

        // AssignmentGroup only has LockType::Content, so :all is true when content is locked!
        assert!(content_only.editing_restricted(RestrictedModel::AssignmentGroup, EditType::All));

        let all_flag = Restrictions::from_bools(vec![("all".into(), true)]);
        assert!(all_flag.editing_restricted(RestrictedModel::Assignment, EditType::All));
        assert!(all_flag.editing_restricted(RestrictedModel::Assignment, EditType::Only(LockType::DueDates)));

        // Non-restricted lock type for a model returns false for :any
        let points_only = Restrictions::from_bools(vec![("points".into(), true)]);
        assert!(!points_only.editing_restricted(RestrictedModel::Attachment, EditType::Any));
        assert!(points_only.editing_restricted(RestrictedModel::Assignment, EditType::Any));
    }

    #[test]
    fn locked_columns_and_error_message_match_rails() {
        let r = Restrictions::from_bools(vec![
            ("content".into(), true),
            ("due_dates".into(), true),
            ("points".into(), false),
        ]);
        let msg = r.locked_error_message(
            RestrictedModel::Assignment,
            &["due_at", "description", "points_possible", "title"],
        );
        // Content comes before DueDates in Assignment's restricted_column_settings,
        // and within Content, changed_cols order preserves ["description", "title"].
        assert_eq!(
            msg.as_deref(),
            Some("cannot change column(s): description, title, due_at - locked by Master Course")
        );

        let none = r.locked_error_message(RestrictedModel::Assignment, &["points_possible"]);
        assert_eq!(none, None);
    }

    #[test]
    fn downstream_changes_merge_and_encode() {
        let existing = vec!["title".to_string()];
        let merged = merge_downstream_changes(
            &existing,
            RestrictedModel::Assignment,
            &["title", "description", "untracked_col", "due_at"],
            false,
        )
        .unwrap();
        assert_eq!(merged, vec!["title", "description", "due_at"]);

        // Idempotent when already recorded
        assert_eq!(
            merge_downstream_changes(&merged, RestrictedModel::Assignment, &["description"], false),
            None
        );

        // Soft delete replaces workflow_state with manually_deleted
        let del = merge_downstream_changes(
            &[],
            RestrictedModel::WikiPage,
            &["workflow_state"],
            true,
        )
        .unwrap();
        assert_eq!(del, vec!["manually_deleted"]);

        // Attachment replaces file_state with manually_deleted
        let att_del = merge_downstream_changes(
            &[],
            RestrictedModel::Attachment,
            &["file_state"],
            true,
        )
        .unwrap();
        assert_eq!(att_del, vec!["manually_deleted"]);

        let encoded = encode_downstream_changes(&merged);
        assert_eq!(parse_downstream_changes(Some(&encoded)), merged);
    }

    #[test]
    fn collection_downstream_changes_pseudocolumns() {
        let qg = merge_collection_downstream_changes(
            &[],
            RestrictedModel::QuizGroup,
            &["pick_count"],
            false,
        )
        .unwrap();
        assert_eq!(qg, vec!["quiz_groups_points", "quiz_groups_content"]);

        let mt = merge_collection_downstream_changes(
            &[],
            RestrictedModel::MediaTrack,
            &[],
            true,
        )
        .unwrap();
        assert_eq!(mt, vec!["media_tracks_content"]);
    }

    #[test]
    fn parse_by_type_and_tightening() {
        let raw = "---\nAssignment:\n  :content: true\n  :points: false\nWikiPage:\n  :content: false\n";
        let by_type = parse_restrictions_by_type(Some(raw)).unwrap();
        assert_eq!(by_type.len(), 2);
        assert_eq!(by_type[0].0, "Assignment");
        assert!(by_type[0].1.is_locked(LockType::Content));
        assert!(!by_type[0].1.is_locked(LockType::Points));

        let old = Restrictions::from_bools(vec![("content".into(), false)]);
        let new = Restrictions::from_bools(vec![("content".into(), true)]);
        assert!(new.tightens_over(&old));
        assert!(!old.tightens_over(&new));
        assert!(!new.tightens_over(&new));
    }

    #[test]
    fn is_child_content_uses_mastercourse_prefix() {
        assert!(is_child_content(Some("mastercourse_1_42_abcdef")));
        assert!(!is_child_content(Some("mc_123")));
        assert!(!is_child_content(Some("deletedsub_1_mastercourse_1_42_abcdef")));
        assert!(!is_child_content(None));
    }
}
