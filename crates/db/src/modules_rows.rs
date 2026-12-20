//! Database rows and batch queries for the `modules` route group and
//! `canvas_serializers::context_module`.

use std::collections::{BTreeSet, HashMap, HashSet};

use canvas_core::yaml::{self, Value as YamlVal};
use chrono::NaiveDateTime;
use sqlx::{FromRow, PgConnection, PgPool};

pub fn uniq_i64(it: impl IntoIterator<Item = i64>) -> Vec<i64> {
    it.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

// ============================================================================
// Parsed YAML structures
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub struct Prerequisite {
    pub id: i64,
    pub kind: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompletionRequirement {
    pub id: i64,
    pub kind: String,
    pub min_score: Option<f64>,
    pub min_percentage: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RequirementMet {
    pub id: i64,
    pub kind: String,
    pub min_score: Option<f64>,
    pub min_percentage: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IncompleteRequirement {
    pub id: i64,
    pub kind: String,
    pub min_score: Option<f64>,
    pub min_percentage: Option<f64>,
    pub score: Option<f64>,
}

/// Why a stored module YAML column couldn't be read: the YAML itself
/// (`canvas_core::yaml::Error`, which says whether Psych raises too), or a
/// value that does not support the column or entry operation.
#[derive(Clone, Debug, PartialEq)]
pub enum StoredYamlError {
    Yaml(yaml::Error),
    NotArray(&'static str, YamlVal),
    NotEntry(YamlVal),
}

impl std::fmt::Display for StoredYamlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoredYamlError::Yaml(e) => e.fmt(f),
            StoredYamlError::NotArray(column, _) => write!(f, "{column} not an array"),
            StoredYamlError::NotEntry(_) => f.write_str("module requirement entry not a hash"),
        }
    }
}

impl From<StoredYamlError> for String {
    fn from(e: StoredYamlError) -> String {
        e.to_string()
    }
}

fn yaml_hash_pairs(v: &YamlVal) -> Option<&[(YamlVal, YamlVal)]> {
    match v {
        YamlVal::Hash(p) | YamlVal::HashWithIndifferentAccess(p) => Some(p),
        _ => None,
    }
}

fn yaml_get<'a>(pairs: &'a [(YamlVal, YamlVal)], key: &str) -> Option<&'a YamlVal> {
    pairs.iter().find_map(|(k, v)| match k {
        YamlVal::Symbol(s) | YamlVal::Str(s) if s == key => Some(v),
        _ => None,
    })
}

fn yaml_to_i64(v: &YamlVal) -> Option<i64> {
    match v {
        YamlVal::Int(n) => Some(*n),
        YamlVal::Str(s) => s.parse().ok(),
        _ => None,
    }
}

fn yaml_to_str(v: &YamlVal) -> Option<String> {
    match v {
        YamlVal::Str(s) | YamlVal::Symbol(s) => Some(s.clone()),
        _ => None,
    }
}

pub fn parse_prerequisites(raw: Option<&str>) -> Result<Vec<Prerequisite>, StoredYamlError> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let val = yaml::decode(text).map_err(StoredYamlError::Yaml)?;
    match val {
        YamlVal::Nil => Ok(vec![]),
        // gather_prerequisites returns before indexing if any? is false.
        YamlVal::Array(items) if items.iter().all(|v| matches!(v, YamlVal::Nil | YamlVal::Bool(false))) => Ok(vec![]),
        YamlVal::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(pairs) = yaml_hash_pairs(&item) else {
                    return Err(StoredYamlError::NotEntry(item));
                };
                let id = yaml_get(pairs, "id").and_then(yaml_to_i64).unwrap_or(0);
                let kind = yaml_get(pairs, "type")
                    .and_then(yaml_to_str)
                    .unwrap_or_default();
                let name = yaml_get(pairs, "name").and_then(yaml_to_str);
                out.push(Prerequisite { id, kind, name });
            }
            Ok(out)
        }
        YamlVal::Hash(entries) | YamlVal::HashWithIndifferentAccess(entries) if entries.is_empty() => Ok(vec![]),
        other => Err(StoredYamlError::NotArray("prerequisites", other)),
    }
}

pub fn parse_completion_requirements(
    raw: Option<&str>,
) -> Result<Vec<CompletionRequirement>, StoredYamlError> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let val = yaml::decode(text).map_err(StoredYamlError::Yaml)?;
    match val {
        YamlVal::Nil => Ok(vec![]),
        YamlVal::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(pairs) = yaml_hash_pairs(&item) else {
                    return Err(StoredYamlError::NotEntry(item));
                };
                let id = yaml_get(pairs, "id").and_then(yaml_to_i64).unwrap_or(0);
                let kind = yaml_get(pairs, "type")
                    .and_then(yaml_to_str)
                    .unwrap_or_default();
                let min_score = yaml_get(pairs, "min_score").and_then(|v| match v {
                    YamlVal::Nil => None,
                    YamlVal::Str(s) => s.parse().ok(),
                    other => other.as_f64(),
                });
                let min_percentage = yaml_get(pairs, "min_percentage").and_then(|v| match v {
                    YamlVal::Nil => None,
                    YamlVal::Str(s) => s.parse().ok(),
                    other => other.as_f64(),
                });
                out.push(CompletionRequirement {
                    id,
                    kind,
                    min_score,
                    min_percentage,
                });
            }
            Ok(out)
        }
        YamlVal::Hash(entries) | YamlVal::HashWithIndifferentAccess(entries) if entries.is_empty() => Ok(vec![]),
        other => Err(StoredYamlError::NotArray("completion_requirements", other)),
    }
}

pub fn parse_requirements_met(raw: Option<&str>) -> Result<Vec<RequirementMet>, StoredYamlError> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let val = yaml::decode(text).map_err(StoredYamlError::Yaml)?;
    match val {
        YamlVal::Nil => Ok(vec![]),
        YamlVal::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(pairs) = yaml_hash_pairs(&item) else {
                    return Err(StoredYamlError::NotEntry(item));
                };
                let id = yaml_get(pairs, "id").and_then(yaml_to_i64).unwrap_or(0);
                let kind = yaml_get(pairs, "type")
                    .and_then(yaml_to_str)
                    .unwrap_or_default();
                let min_score = yaml_get(pairs, "min_score").and_then(|v| v.as_f64());
                let min_percentage = yaml_get(pairs, "min_percentage").and_then(|v| v.as_f64());
                out.push(RequirementMet {
                    id,
                    kind,
                    min_score,
                    min_percentage,
                });
            }
            Ok(out)
        }
        other => Err(StoredYamlError::NotArray("requirements_met", other)),
    }
}

pub fn parse_incomplete_requirements(
    raw: Option<&str>,
) -> Result<Vec<IncompleteRequirement>, StoredYamlError> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let val = yaml::decode(text).map_err(StoredYamlError::Yaml)?;
    match val {
        YamlVal::Nil => Ok(vec![]),
        YamlVal::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(pairs) = yaml_hash_pairs(&item) else {
                    return Err(StoredYamlError::NotEntry(item));
                };
                let id = yaml_get(pairs, "id").and_then(yaml_to_i64).unwrap_or(0);
                let kind = yaml_get(pairs, "type")
                    .and_then(yaml_to_str)
                    .unwrap_or_default();
                let min_score = yaml_get(pairs, "min_score").and_then(|v| v.as_f64());
                let min_percentage = yaml_get(pairs, "min_percentage").and_then(|v| v.as_f64());
                let score = yaml_get(pairs, "score").and_then(|v| v.as_f64());
                out.push(IncompleteRequirement {
                    id,
                    kind,
                    min_score,
                    min_percentage,
                    score,
                });
            }
            Ok(out)
        }
        other => Err(StoredYamlError::NotArray("incomplete_requirements", other)),
    }
}

pub fn dump_prerequisites(prereqs: &[Prerequisite]) -> String {
    let arr: Vec<YamlVal> = prereqs
        .iter()
        .map(|p| {
            let mut pairs = vec![
                (YamlVal::Symbol("id".into()), YamlVal::Int(p.id)),
                (
                    YamlVal::Symbol("type".into()),
                    YamlVal::Str(p.kind.clone()),
                ),
            ];
            if let Some(name) = &p.name {
                pairs.push((YamlVal::Symbol("name".into()), YamlVal::Str(name.clone())));
            }
            YamlVal::Hash(pairs)
        })
        .collect();
    yaml::encode(&YamlVal::Array(arr))
}

pub fn dump_completion_requirements(reqs: &[CompletionRequirement]) -> String {
    let arr: Vec<YamlVal> = reqs
        .iter()
        .map(|r| {
            let mut pairs = vec![
                (YamlVal::Symbol("id".into()), YamlVal::Int(r.id)),
                (
                    YamlVal::Symbol("type".into()),
                    YamlVal::Str(r.kind.clone()),
                ),
            ];
            if let Some(ms) = r.min_score {
                pairs.push((YamlVal::Symbol("min_score".into()), YamlVal::Float(ms)));
            }
            if let Some(mp) = r.min_percentage {
                pairs.push((
                    YamlVal::Symbol("min_percentage".into()),
                    YamlVal::Float(mp),
                ));
            }
            YamlVal::Hash(pairs)
        })
        .collect();
    yaml::encode(&YamlVal::Array(arr))
}

pub fn dump_requirements_met(reqs: &[RequirementMet]) -> String {
    let arr: Vec<YamlVal> = reqs
        .iter()
        .map(|r| {
            let mut pairs = vec![
                (YamlVal::Symbol("id".into()), YamlVal::Int(r.id)),
                (
                    YamlVal::Symbol("type".into()),
                    YamlVal::Str(r.kind.clone()),
                ),
            ];
            if let Some(ms) = r.min_score {
                pairs.push((YamlVal::Symbol("min_score".into()), YamlVal::Float(ms)));
            }
            if let Some(mp) = r.min_percentage {
                pairs.push((
                    YamlVal::Symbol("min_percentage".into()),
                    YamlVal::Float(mp),
                ));
            }
            YamlVal::Hash(pairs)
        })
        .collect();
    yaml::encode(&YamlVal::Array(arr))
}

pub fn dump_incomplete_requirements(reqs: &[IncompleteRequirement]) -> String {
    let arr: Vec<YamlVal> = reqs
        .iter()
        .map(|r| {
            let mut pairs = vec![
                (YamlVal::Symbol("id".into()), YamlVal::Int(r.id)),
                (
                    YamlVal::Symbol("type".into()),
                    YamlVal::Str(r.kind.clone()),
                ),
            ];
            if let Some(ms) = r.min_score {
                pairs.push((YamlVal::Symbol("min_score".into()), YamlVal::Float(ms)));
            }
            if let Some(mp) = r.min_percentage {
                pairs.push((
                    YamlVal::Symbol("min_percentage".into()),
                    YamlVal::Float(mp),
                ));
            }
            pairs.push((
                YamlVal::Symbol("score".into()),
                r.score.map(YamlVal::Float).unwrap_or(YamlVal::Nil),
            ));
            YamlVal::Hash(pairs)
        })
        .collect();
    yaml::encode(&YamlVal::Array(arr))
}

// ============================================================================
// Core Row Structs
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CourseRow {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub wiki_id: Option<i64>,
    pub settings: Option<String>,
    pub horizon_course: Option<bool>,
    pub locale: Option<String>,
    pub time_zone: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ContextModuleRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub name: Option<String>,
    pub position: Option<i32>,
    pub prerequisites: Option<String>,
    pub completion_requirements: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub workflow_state: String,
    pub deleted_at: Option<NaiveDateTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub require_sequential_progress: Option<bool>,
    pub completion_events: Option<String>,
    pub requirement_count: Option<i32>,
    pub root_account_id: Option<i64>,
}

impl ContextModuleRow {
    pub fn active(&self) -> bool {
        self.workflow_state == "active"
    }

    pub fn unpublished(&self) -> bool {
        self.workflow_state == "unpublished"
    }

    pub fn deleted(&self) -> bool {
        self.workflow_state == "deleted"
    }

    pub fn publish_final_grade(&self) -> bool {
        self.completion_events
            .as_deref()
            .unwrap_or("")
            .split(',')
            .any(|s| s == "publish_final_grade")
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct ContentTagRow {
    pub id: i64,
    pub content_id: Option<i64>,
    pub content_type: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub title: Option<String>,
    pub tag: Option<String>,
    pub url: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub comments: Option<String>,
    pub tag_type: Option<String>,
    pub context_module_id: Option<i64>,
    pub position: Option<i32>,
    pub indent: Option<i32>,
    pub learning_outcome_id: Option<i64>,
    pub context_code: Option<String>,
    pub workflow_state: String,
    pub associated_asset_id: Option<i64>,
    pub associated_asset_type: Option<String>,
    pub new_tab: Option<bool>,
    pub link_settings: Option<String>,
    pub root_account_id: i64,
    pub external_data: Option<String>,
}

impl ContentTagRow {
    pub fn active(&self) -> bool {
        self.workflow_state == "active"
    }

    pub fn unpublished(&self) -> bool {
        self.workflow_state == "unpublished"
    }

    pub fn deleted(&self) -> bool {
        self.workflow_state == "deleted"
    }

    pub fn content_type_str(&self) -> &str {
        self.content_type.as_deref().unwrap_or("")
    }

    pub fn can_set_estimated_duration(&self) -> bool {
        matches!(
            self.content_type_str(),
            "Attachment"
                | "Assignment"
                | "WikiPage"
                | "Quizzes::Quiz"
                | "DiscussionTopic"
                | "ContextExternalTool"
                | "ExternalUrl"
        )
    }

    pub fn can_have_assignment(&self) -> bool {
        matches!(
            self.content_type_str(),
            "Assignment" | "DiscussionTopic" | "Quizzes::Quiz" | "WikiPage"
        )
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct ProgressionRow {
    pub id: i64,
    pub context_module_id: Option<i64>,
    pub user_id: Option<i64>,
    pub requirements_met: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub collapsed: Option<bool>,
    pub current_position: Option<i32>,
    pub completed_at: Option<NaiveDateTime>,
    pub current: Option<bool>,
    pub lock_version: i32,
    pub evaluated_at: Option<NaiveDateTime>,
    pub incomplete_requirements: Option<String>,
    pub root_account_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct WikiPageMeta {
    pub id: i64,
    pub url: Option<String>,
    pub title: Option<String>,
    pub workflow_state: String,
    pub wiki_id: i64,
    pub publish_at: Option<NaiveDateTime>,
    pub todo_date: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub assignment_id: Option<i64>,
    pub could_be_locked: Option<bool>,
    pub only_visible_to_overrides: bool,
    pub current_lookup_id: Option<i64>,
    pub lookup_slug: Option<String>,
    /// Per live module tag, as on [`DiscussionMeta`].
    pub tag_module_states: Vec<String>,
    pub tag_module_unlocks: Vec<Option<NaiveDateTime>>,
    pub tag_module_gated: Vec<bool>,
    pub tag_module_ids: Vec<i64>,
    pub tag_positions: Vec<Option<i32>>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AttachmentMeta {
    pub id: i64,
    pub display_name: Option<String>,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub file_state: Option<String>,
    pub locked: Option<bool>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub visibility_level: Option<String>,
    pub folder_id: Option<i64>,
    pub usage_rights_id: Option<i64>,
    pub workflow_state: String,
    pub uuid: Option<String>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    /// The `usage_rights` row's attributes as JSON (column order), if it exists.
    pub usage_rights_json: Option<String>,
    pub could_be_locked: Option<bool>,
    /// The `thumb` thumbnail (`has_one :thumbnail`) and a `media_objects` row.
    pub thumb_id: Option<i64>,
    pub thumb_uuid: Option<String>,
    pub media_id: Option<String>,
    /// The folder and its ancestors: `[{locked, lock_at, unlock_at, workflow_state}]`.
    pub folder_chain_json: Option<String>,
    pub tag_module_states: Vec<String>,
    pub tag_module_unlocks: Vec<Option<NaiveDateTime>>,
    pub tag_module_gated: Vec<bool>,
    pub tag_module_ids: Vec<i64>,
    pub tag_positions: Vec<Option<i32>>,
}

impl AttachmentMeta {
    /// Attachment#can_unpublish? only permits a simple published file.
    pub fn can_unpublish(&self) -> bool {
        self.locked != Some(true)
            && self.file_state.as_deref() == Some("available")
            && self.lock_at.is_none()
            && self.unlock_at.is_none()
            && self
                .visibility_level
                .as_deref()
                .is_none_or(|v| v.is_empty() || v == "inherit")
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct QuizMeta {
    pub id: i64,
    pub title: Option<String>,
    pub assignment_id: Option<i64>,
    pub workflow_state: String,
    pub quiz_type: Option<String>,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
    pub could_be_locked: Option<bool>,
    /// Active overrides on the quiz or its assignment.
    pub has_active_overrides: bool,
    /// Any quiz submission with `manually_unlocked` (for any user).
    pub any_manually_unlocked: bool,
    /// Users whose quiz submission is `manually_unlocked`.
    pub manually_unlocked_user_ids: Vec<i64>,
    pub assignment_could_be_locked: Option<bool>,
    pub assignment_unlock_at: Option<NaiveDateTime>,
    pub assignment_lock_at: Option<NaiveDateTime>,
    /// The quiz's assignment has its own module tags.
    pub assignment_has_module_tags: bool,
    /// Per live module tag of this content (ordered by tag id): the module's
    /// `workflow_state` (NULL module -> "deleted"), `unlock_at`, and whether
    /// prerequisites or sequential progress gate it.
    pub tag_module_states: Vec<String>,
    pub tag_module_unlocks: Vec<Option<NaiveDateTime>>,
    pub tag_module_gated: Vec<bool>,
    pub tag_module_ids: Vec<i64>,
    pub tag_positions: Vec<Option<i32>>,
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionMeta {
    pub id: i64,
    pub title: Option<String>,
    pub assignment_id: Option<i64>,
    pub workflow_state: String,
    pub group_category_id: Option<i64>,
    pub todo_date: Option<NaiveDateTime>,
    pub delayed_post_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub reply_to_entry_required_count: Option<i32>,
    pub could_be_locked: Option<bool>,
    /// The raw `unlock_at` column (`DiscussionTopic#unlock_at` falls back to `delayed_post_at`).
    pub unlock_at: Option<NaiveDateTime>,
    pub locked: Option<bool>,
    pub root_topic_id: Option<i64>,
    /// `all_assignment_overrides.active.exists?`
    pub has_active_overrides: bool,
    /// Per live module tag of this content (ordered by tag id): the module's
    /// `workflow_state` (NULL module -> "deleted"), `unlock_at`, and whether
    /// prerequisites or sequential progress gate it.
    pub tag_module_states: Vec<String>,
    pub tag_module_unlocks: Vec<Option<NaiveDateTime>>,
    pub tag_module_gated: Vec<bool>,
    pub tag_module_ids: Vec<i64>,
    pub tag_positions: Vec<Option<i32>>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ExternalToolMeta {
    pub id: i64,
    pub tool_id: Option<String>,
    pub url: Option<String>,
    pub name: Option<String>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct EstimatedDurationRow {
    pub id: i64,
    pub duration_secs: Option<i64>,
    pub content_tag_id: Option<i64>,
    pub assignment_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub quiz_id: Option<i64>,
    pub wiki_page_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentBasicMeta {
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
    pub submission_types: Option<String>,
    pub workflow_state: String,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
    pub peer_reviews: Option<bool>,
    pub has_sub_assignments: bool,
    pub parent_assignment_id: Option<i64>,
    pub sub_assignment_tag: Option<String>,
    pub peer_review_count: Option<i32>,
    pub quiz_lti: bool,
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleOverrideRow {
    pub id: i64,
    pub context_module_id: Option<i64>,
    pub title: Option<String>,
    pub set_type: String,
    pub set_id: Option<i64>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct ConditionalReleaseRuleRow {
    pub id: i64,
    pub course_id: Option<i64>,
    pub trigger_assignment_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct ScoringRangeRow {
    pub id: i64,
    pub rule_id: i64,
    pub lower_bound: Option<f64>,
    pub upper_bound: Option<f64>,
    pub position: Option<i32>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentSetRow {
    pub id: i64,
    pub scoring_range_id: i64,
    pub position: Option<i32>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentSetAssocRow {
    pub id: i64,
    pub assignment_set_id: Option<i64>,
    pub assignment_id: Option<i64>,
    pub position: Option<i32>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentSetActionRow {
    pub id: i64,
    pub action: String,
    pub source: String,
    pub student_id: i64,
    pub actor_id: i64,
    pub assignment_set_id: Option<i64>,
    pub created_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct MasterContentTagRow {
    pub content_tag_id: i64,
    pub restrictions: Option<String>,
    pub is_restricted: bool,
}

// ============================================================================
// Core Read Queries
// ============================================================================

pub async fn find_course(pool: &PgPool, course_id: i64) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, root_account_id, name, workflow_state, wiki_id, settings,
                horizon_course, locale, time_zone
         FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn course_modules(
    pool: &PgPool,
    course_id: i64,
    include_unpublished: bool,
) -> Result<Vec<ContextModuleRow>, sqlx::Error> {
    let sql = if include_unpublished {
        "SELECT id, context_id, context_type, name, position, prerequisites,
                completion_requirements, created_at, updated_at, workflow_state, deleted_at,
                unlock_at, require_sequential_progress, completion_events, requirement_count,
                root_account_id
         FROM context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY position, id"
    } else {
        "SELECT id, context_id, context_type, name, position, prerequisites,
                completion_requirements, created_at, updated_at, workflow_state, deleted_at,
                unlock_at, require_sequential_progress, completion_events, requirement_count,
                root_account_id
         FROM context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'active'
         ORDER BY position, id"
    };
    sqlx::query_as(sql).bind(course_id).fetch_all(pool).await
}

pub async fn context_modules_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<ContextModuleRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_id, context_type, name, position, prerequisites,
                completion_requirements, created_at, updated_at, workflow_state, deleted_at,
                unlock_at, require_sequential_progress, completion_events, requirement_count,
                root_account_id
         FROM context_modules WHERE id = ANY($1)
         ORDER BY position, id",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn context_module_names_not_deleted(
    pool: &PgPool,
    course_id: i64,
) -> Result<HashMap<i64, String>, sqlx::Error> {
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, name FROM context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name)| (id, name.unwrap_or_default()))
        .collect())
}

pub async fn context_module_tags_for_modules(
    pool: &PgPool,
    module_ids: &[i64],
    include_unpublished: bool,
) -> Result<Vec<ContentTagRow>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = if include_unpublished {
        "SELECT id, content_id, content_type, context_id, context_type, title, tag, url,
                created_at, updated_at, comments, tag_type, context_module_id, position, indent,
                learning_outcome_id, context_code, workflow_state, associated_asset_id,
                associated_asset_type, new_tab, link_settings::text, root_account_id,
                external_data::text
         FROM content_tags
         WHERE context_module_id = ANY($1) AND workflow_state <> 'deleted'
         ORDER BY position, title"
    } else {
        "SELECT id, content_id, content_type, context_id, context_type, title, tag, url,
                created_at, updated_at, comments, tag_type, context_module_id, position, indent,
                learning_outcome_id, context_code, workflow_state, associated_asset_id,
                associated_asset_type, new_tab, link_settings::text, root_account_id,
                external_data::text
         FROM content_tags
         WHERE context_module_id = ANY($1) AND workflow_state = 'active'
         ORDER BY position, title"
    };
    sqlx::query_as(sql).bind(module_ids).fetch_all(pool).await
}

pub async fn course_context_module_tags(
    pool: &PgPool,
    course_id: i64,
    include_unpublished: bool,
) -> Result<Vec<ContentTagRow>, sqlx::Error> {
    let sql = if include_unpublished {
        "SELECT ct.id, ct.content_id, ct.content_type, ct.context_id, ct.context_type,
                ct.title, ct.tag, ct.url, ct.created_at, ct.updated_at, ct.comments,
                ct.tag_type, ct.context_module_id, ct.position, ct.indent,
                ct.learning_outcome_id, ct.context_code, ct.workflow_state,
                ct.associated_asset_id, ct.associated_asset_type, ct.new_tab,
                ct.link_settings::text, ct.root_account_id, ct.external_data::text
         FROM content_tags ct
         INNER JOIN context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.context_type = 'Course' AND ct.context_id = $1
           AND ct.tag_type = 'context_module'
           AND ct.workflow_state <> 'deleted'
           AND cm.workflow_state <> 'deleted'
         ORDER BY ct.position, ct.id"
    } else {
        "SELECT ct.id, ct.content_id, ct.content_type, ct.context_id, ct.context_type,
                ct.title, ct.tag, ct.url, ct.created_at, ct.updated_at, ct.comments,
                ct.tag_type, ct.context_module_id, ct.position, ct.indent,
                ct.learning_outcome_id, ct.context_code, ct.workflow_state,
                ct.associated_asset_id, ct.associated_asset_type, ct.new_tab,
                ct.link_settings::text, ct.root_account_id, ct.external_data::text
         FROM content_tags ct
         INNER JOIN context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.context_type = 'Course' AND ct.context_id = $1
           AND ct.tag_type = 'context_module'
           AND ct.workflow_state = 'active'
           AND cm.workflow_state = 'active'
         ORDER BY ct.position, ct.id"
    };
    sqlx::query_as(sql).bind(course_id).fetch_all(pool).await
}

pub async fn content_tags_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<ContentTagRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, content_id, content_type, context_id, context_type, title, tag, url,
                created_at, updated_at, comments, tag_type, context_module_id, position, indent,
                learning_outcome_id, context_code, workflow_state, associated_asset_id,
                associated_asset_type, new_tab, link_settings::text, root_account_id,
                external_data::text
         FROM content_tags WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Exact SQL for `Course#sequential_module_item_ids`.
pub async fn sequential_module_item_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT ct.id
         FROM content_tags ct
         INNER JOIN context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.context_type = 'Course' AND ct.context_id = $1
           AND ct.tag_type = 'context_module'
           AND ct.workflow_state <> 'deleted'
           AND cm.workflow_state <> 'deleted'
           AND ct.content_type <> 'ContextModuleSubHeader'
         ORDER BY COALESCE(cm.position, 0), cm.id, ct.position NULLS LAST",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Differentiated Assignment / Selective Release Visibility Queries
// ============================================================================

/// Exact union of `ModuleVisibleToStudentRepository`'s 4 queries.
pub async fn visible_module_ids_for_students(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT o.id
         FROM context_modules o
         JOIN enrollments e
           ON e.course_id = o.context_id AND o.context_type = 'Course'
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
         LEFT JOIN assignment_overrides ao
           ON ao.context_module_id = o.id AND ao.workflow_state = 'active'
         WHERE e.user_id = ANY($1) AND e.course_id = $2
           AND o.workflow_state NOT IN ('deleted', 'unpublished')
           AND ao.context_module_id IS NULL
         UNION
         SELECT DISTINCT o.id
         FROM context_modules o
         JOIN enrollments e
           ON e.course_id = o.context_id AND o.context_type = 'Course'
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
         INNER JOIN assignment_overrides ao
           ON e.course_section_id = ao.set_id AND ao.set_type = 'CourseSection'
           AND ao.context_module_id = o.id AND ao.workflow_state = 'active'
         WHERE e.user_id = ANY($1) AND e.course_id = $2
           AND o.workflow_state NOT IN ('deleted', 'unpublished')
           AND ao.unassign_item = FALSE
         UNION
         SELECT DISTINCT o.id
         FROM context_modules o
         JOIN enrollments e
           ON e.course_id = o.context_id AND o.context_type = 'Course'
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
         INNER JOIN assignment_overrides ao
           ON ao.set_type = 'Group' AND ao.context_module_id = o.id
           AND ao.workflow_state = 'active'
         INNER JOIN groups g ON g.id = ao.set_id
         INNER JOIN group_memberships gm ON gm.group_id = g.id AND gm.user_id = e.user_id
         WHERE e.user_id = ANY($1) AND e.course_id = $2
           AND o.workflow_state NOT IN ('deleted', 'unpublished')
           AND g.workflow_state <> 'deleted' AND g.non_collaborative IS TRUE
           AND gm.workflow_state <> 'deleted'
         UNION
         SELECT DISTINCT o.id
         FROM context_modules o
         JOIN enrollments e
           ON e.course_id = o.context_id AND o.context_type = 'Course'
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
         INNER JOIN assignment_overrides ao
           ON ao.context_module_id = o.id AND ao.set_type = 'ADHOC'
           AND ao.workflow_state = 'active'
         INNER JOIN assignment_override_students aos
           ON ao.id = aos.assignment_override_id AND aos.user_id = e.user_id
           AND aos.workflow_state <> 'deleted'
         WHERE e.user_id = ANY($1) AND e.course_id = $2
           AND o.workflow_state NOT IN ('deleted', 'unpublished')
           AND ao.unassign_item = FALSE",
    )
    .bind(user_ids)
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

/// Checks if a course has any active `assignment_overrides` on modules, assignments,
/// wiki pages, quizzes, or discussions (fast-path check for DA filtering).
pub async fn course_has_selective_release_overrides(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM assignment_overrides ao
         LEFT JOIN context_modules cm ON cm.id = ao.context_module_id
         LEFT JOIN assignments a ON a.id = ao.assignment_id
         LEFT JOIN quizzes q ON q.id = ao.quiz_id
         LEFT JOIN wiki_pages wp ON wp.id = ao.wiki_page_id
         LEFT JOIN discussion_topics dt ON dt.id = ao.discussion_topic_id
         WHERE ao.workflow_state = 'active'
           AND (
             (cm.context_type = 'Course' AND cm.context_id = $1)
             OR (a.context_type = 'Course' AND a.context_id = $1 AND (a.only_visible_to_overrides = TRUE OR ao.unassign_item = TRUE))
             OR (q.context_type = 'Course' AND q.context_id = $1 AND (q.only_visible_to_overrides = TRUE OR ao.unassign_item = TRUE))
             OR (wp.context_type = 'Course' AND wp.context_id = $1 AND (wp.only_visible_to_overrides = TRUE OR ao.unassign_item = TRUE))
             OR (dt.context_type = 'Course' AND dt.context_id = $1)
           )
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    if exists.is_some() {
        return Ok(true);
    }
    // Also check if any item has only_visible_to_overrides = TRUE (even with 0 overrides -> hidden from students!)
    let only_ov: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM assignments
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' AND only_visible_to_overrides = TRUE
         UNION ALL
         SELECT 1 FROM quizzes
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' AND only_visible_to_overrides = TRUE
         UNION ALL
         SELECT 1 FROM wiki_pages
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' AND only_visible_to_overrides = TRUE
         UNION ALL
         SELECT 1 FROM discussion_topics
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' AND is_section_specific = TRUE
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(only_ov.is_some())
}

/// Active `assignment_overrides` on modules in a course.
pub async fn active_module_override_ids_for_course(
    pool: &PgPool,
    course_id: i64,
) -> Result<HashSet<i64>, sqlx::Error> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT ao.context_module_id
         FROM assignment_overrides ao
         JOIN context_modules cm ON cm.id = ao.context_module_id
         WHERE cm.context_type = 'Course' AND cm.context_id = $1
           AND ao.workflow_state = 'active'
           AND ao.context_module_id IS NOT NULL",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

/// Visible assignment IDs for students in a course (exact DA SQL: everyone, section, group, adhoc, minus unassigned).
pub async fn visible_assignment_ids_for_students(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    assignment_visibility_ids(pool, course_id, user_ids, None).await
}

/// The inverse projection of the same visibility query, used by
/// Assignment#students_with_visibility after enrollment filtering.
pub async fn visible_students_for_assignment(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    assignment_id: i64,
) -> Result<HashSet<i64>, sqlx::Error> {
    assignment_visibility_ids(pool, course_id, user_ids, Some(assignment_id)).await
}

async fn assignment_visibility_ids(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    assignment_id: Option<i64>,
) -> Result<HashSet<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let projection = if assignment_id.is_some() { "vis.user_id" } else { "vis.id" };
    let sql = assignment_visibility_sql(projection);
    let ids: Vec<i64> = sqlx::query_scalar(&sql)
        .bind(user_ids)
        .bind(course_id)
        .bind(assignment_id.as_ref().map(std::slice::from_ref))
        .fetch_all(pool)
        .await?;
    Ok(ids.into_iter().collect())
}

/// AssignmentVisibilityService.users_with_visibility_by_assignment, in one query per course.
pub async fn assignment_student_pairs(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    assignment_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if user_ids.is_empty() || assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(&assignment_visibility_sql("vis.id, vis.user_id"))
        .bind(user_ids)
        .bind(course_id)
        .bind(assignment_ids)
        .fetch_all(pool)
        .await
}

fn assignment_visibility_sql(projection: &'static str) -> String {
    format!(
        "WITH user_enr AS (
           SELECT e.user_id, e.course_id, e.course_section_id
           FROM enrollments e
           WHERE e.course_id = $2 AND e.user_id = ANY($1)
             AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
             AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
         ),
         asg_mod AS (
           SELECT ct.content_id AS assignment_id, cm.id AS module_id
           FROM content_tags ct
           JOIN context_modules cm ON cm.id = ct.context_module_id AND cm.workflow_state <> 'deleted'
           WHERE ct.context_type = 'Course' AND ct.context_id = $2
             AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted'
             AND ct.content_type = 'Assignment'
           UNION
           SELECT dt.assignment_id, cm.id AS module_id
           FROM content_tags ct
           JOIN context_modules cm ON cm.id = ct.context_module_id AND cm.workflow_state <> 'deleted'
           JOIN discussion_topics dt ON dt.id = ct.content_id AND dt.assignment_id IS NOT NULL
           WHERE ct.context_type = 'Course' AND ct.context_id = $2
             AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted'
             AND ct.content_type = 'DiscussionTopic'
           UNION
           SELECT q.assignment_id, cm.id AS module_id
           FROM content_tags ct
           JOIN context_modules cm ON cm.id = ct.context_module_id AND cm.workflow_state <> 'deleted'
           JOIN quizzes q ON q.id = ct.content_id AND q.assignment_id IS NOT NULL
           WHERE ct.context_type = 'Course' AND ct.context_id = $2
             AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted'
             AND ct.content_type = 'Quizzes::Quiz'
         ),
         vis AS (
           -- everyone
           SELECT o.id, e.user_id
           FROM assignments o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN asg_mod am ON am.assignment_id = o.id
           LEFT JOIN assignment_overrides ao
             ON ao.context_module_id = am.module_id AND ao.workflow_state = 'active'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND ($3::bigint[] IS NULL OR o.id = ANY($3))
             AND o.only_visible_to_overrides = FALSE
             AND (am.module_id IS NULL OR ao.context_module_id IS NULL)
           UNION
           -- Course override
           SELECT o.id, e.user_id
           FROM assignments o
           JOIN user_enr e ON e.course_id = o.context_id
           JOIN assignment_overrides ao
             ON ao.assignment_id = o.id AND ao.set_type = 'Course' AND ao.set_id = e.course_id
             AND ao.workflow_state = 'active'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND ($3::bigint[] IS NULL OR o.id = ANY($3))
           UNION
           -- Section override (assignment or module)
           SELECT o.id, e.user_id
           FROM assignments o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN asg_mod am ON am.assignment_id = o.id
           JOIN assignment_overrides ao
             ON ao.set_type = 'CourseSection' AND ao.set_id = e.course_section_id
             AND (ao.assignment_id = o.id OR ao.context_module_id = am.module_id)
             AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND ($3::bigint[] IS NULL OR o.id = ANY($3))
           UNION
           -- Group override (assignment or module)
           SELECT o.id, e.user_id
           FROM assignments o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN asg_mod am ON am.assignment_id = o.id
           JOIN assignment_overrides ao
             ON ao.set_type = 'Group'
             AND (ao.assignment_id = o.id OR ao.context_module_id = am.module_id)
             AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE
           JOIN groups g ON g.id = ao.set_id AND g.workflow_state <> 'deleted'
           JOIN group_memberships gm ON gm.group_id = g.id AND gm.user_id = e.user_id AND gm.workflow_state = 'accepted'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND ($3::bigint[] IS NULL OR o.id = ANY($3))
           UNION
           -- ADHOC override (assignment or module)
           SELECT o.id, e.user_id
           FROM assignments o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN asg_mod am ON am.assignment_id = o.id
           JOIN assignment_overrides ao
             ON ao.set_type = 'ADHOC'
             AND (ao.assignment_id = o.id OR ao.context_module_id = am.module_id)
             AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE
           JOIN assignment_override_students aos
             ON aos.assignment_override_id = ao.id AND aos.user_id = e.user_id AND aos.workflow_state <> 'deleted'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND ($3::bigint[] IS NULL OR o.id = ANY($3))
         ),
         unassigned AS (
           SELECT o.id, e.user_id
           FROM assignments o
           JOIN user_enr e ON e.course_id = o.context_id
           JOIN assignment_overrides ao
             ON ao.assignment_id = o.id AND ao.workflow_state = 'active' AND ao.unassign_item = TRUE
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND (
               (ao.set_type = 'CourseSection' AND ao.set_id = e.course_section_id)
               OR (ao.set_type = 'ADHOC' AND EXISTS (
                 SELECT 1 FROM assignment_override_students aos
                 WHERE aos.assignment_override_id = ao.id AND aos.user_id = e.user_id AND aos.workflow_state <> 'deleted'
               ))
               OR (ao.set_type = 'Group' AND EXISTS (
                 SELECT 1 FROM groups g
                 JOIN group_memberships gm ON gm.group_id = g.id
                 WHERE g.id = ao.set_id AND g.non_collaborative = TRUE AND gm.user_id = e.user_id AND gm.workflow_state = 'accepted'
               ))
             )
         )
         SELECT DISTINCT {projection} FROM vis
         WHERE NOT EXISTS (SELECT 1 FROM unassigned u WHERE u.id = vis.id AND u.user_id = vis.user_id)"
    )
}

/// Visible wiki page IDs for students in a course.
pub async fn visible_wiki_page_ids_for_students(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "WITH user_enr AS (
           SELECT e.user_id, e.course_id, e.course_section_id
           FROM enrollments e
           WHERE e.course_id = $2 AND e.user_id = ANY($1)
             AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
             AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
         )
         SELECT DISTINCT o.id
         FROM wiki_pages o
         JOIN user_enr e ON e.course_id = o.context_id
         LEFT JOIN content_tags t
           ON t.content_id = o.id AND t.content_type = 'WikiPage'
           AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
         LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
         LEFT JOIN assignment_overrides ao
           ON m.id = ao.context_module_id AND ao.workflow_state = 'active'
         WHERE o.context_type = 'Course' AND o.context_id = $2
           AND o.workflow_state NOT IN ('deleted', 'unpublished')
           AND o.only_visible_to_overrides = FALSE
           AND (m.id IS NULL OR ao.context_module_id IS NULL)
         UNION
         SELECT DISTINCT o.id
         FROM wiki_pages o
         JOIN user_enr e ON e.course_id = o.context_id
         LEFT JOIN content_tags t
           ON t.content_id = o.id AND t.content_type = 'WikiPage'
           AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
         LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
         JOIN assignment_overrides ao
           ON (ao.wiki_page_id = o.id OR ao.context_module_id = m.id)
           AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE
         WHERE o.context_type = 'Course' AND o.context_id = $2
           AND o.workflow_state NOT IN ('deleted', 'unpublished')
           AND (
             (ao.set_type = 'CourseSection' AND ao.set_id = e.course_section_id)
             OR (ao.set_type = 'Course' AND ao.set_id = e.course_id)
             OR (ao.set_type = 'ADHOC' AND EXISTS (
               SELECT 1 FROM assignment_override_students aos
               WHERE aos.assignment_override_id = ao.id AND aos.user_id = e.user_id AND aos.workflow_state <> 'deleted'
             ))
             OR (ao.set_type = 'Group' AND EXISTS (
               SELECT 1 FROM groups g
               JOIN group_memberships gm ON gm.group_id = g.id
               WHERE g.id = ao.set_id AND g.non_collaborative = TRUE AND gm.user_id = e.user_id AND gm.workflow_state = 'accepted'
             ))
           )",
    )
    .bind(user_ids)
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

/// Visible quiz IDs for students in a course (`QuizVisibility::Repositories::QuizVisibleToStudentRepository`).
pub async fn visible_quiz_ids_for_students(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "WITH user_enr AS (
           SELECT e.user_id, e.course_id, e.course_section_id
           FROM enrollments e
           WHERE e.course_id = $2 AND e.user_id = ANY($1)
             AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
             AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
         ),
         vis_pairs AS (
           -- quizzes visible to everyone
           SELECT DISTINCT o.id AS quiz_id, e.user_id
           FROM quizzes o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'Quizzes::Quiz'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           LEFT JOIN assignment_overrides ao
             ON m.id = ao.context_module_id AND ao.workflow_state = 'active'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND o.only_visible_to_overrides = FALSE
             AND (m.id IS NULL OR ao.context_module_id IS NULL)
           UNION
           -- quizzes visible to sections (quiz or module override)
           SELECT DISTINCT o.id AS quiz_id, e.user_id
           FROM quizzes o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'Quizzes::Quiz'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           JOIN assignment_overrides ao
             ON e.course_section_id = ao.set_id AND ao.set_type = 'CourseSection'
             AND (ao.quiz_id = o.id OR ao.context_module_id = m.id)
             AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND (m.id IS NOT NULL OR o.only_visible_to_overrides = TRUE)
           EXCEPT
           -- remove quizzes with unassigned section overrides
           SELECT DISTINCT o.id AS quiz_id, e.user_id
           FROM quizzes o
           JOIN user_enr e ON e.course_id = o.context_id
           JOIN assignment_overrides ao
             ON e.course_section_id = ao.set_id AND ao.set_type = 'CourseSection'
             AND ao.quiz_id = o.id AND ao.workflow_state = 'active' AND ao.unassign_item = TRUE
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
           UNION
           -- quizzes visible to non-collaborative groups
           SELECT DISTINCT o.id AS quiz_id, e.user_id
           FROM quizzes o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'Quizzes::Quiz'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           JOIN assignment_overrides ao
             ON (ao.quiz_id = o.id OR ao.context_module_id = m.id)
             AND ao.set_type = 'Group' AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE
           JOIN groups g ON g.id = ao.set_id AND g.non_collaborative = TRUE
           JOIN group_memberships gm
             ON gm.group_id = g.id AND gm.user_id = e.user_id AND gm.workflow_state = 'accepted'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND (m.id IS NOT NULL OR o.only_visible_to_overrides = TRUE)
           EXCEPT
           -- remove quizzes with unassigned non-collaborative group overrides
           SELECT DISTINCT o.id AS quiz_id, e.user_id
           FROM quizzes o
           JOIN user_enr e ON e.course_id = o.context_id
           JOIN assignment_overrides ao
             ON ao.quiz_id = o.id AND ao.set_type = 'Group'
             AND ao.workflow_state = 'active' AND ao.unassign_item = TRUE
           JOIN groups g ON g.id = ao.set_id AND g.non_collaborative = TRUE
           JOIN group_memberships gm
             ON gm.group_id = g.id AND gm.user_id = e.user_id AND gm.workflow_state = 'accepted'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
           UNION
           -- quizzes with adhoc overrides
           SELECT DISTINCT o.id AS quiz_id, e.user_id
           FROM quizzes o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'Quizzes::Quiz'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           JOIN assignment_overrides ao
             ON (ao.quiz_id = o.id OR ao.context_module_id = m.id)
             AND ao.set_type = 'ADHOC' AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE
           JOIN assignment_override_students aos
             ON ao.id = aos.assignment_override_id AND aos.user_id = e.user_id AND aos.workflow_state <> 'deleted'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND (m.id IS NOT NULL OR o.only_visible_to_overrides = TRUE)
           EXCEPT
           -- remove quizzes with unassigned adhoc overrides
           SELECT DISTINCT o.id AS quiz_id, e.user_id
           FROM quizzes o
           JOIN user_enr e ON e.course_id = o.context_id
           JOIN assignment_overrides ao
             ON ao.quiz_id = o.id AND ao.set_type = 'ADHOC'
             AND ao.workflow_state = 'active' AND ao.unassign_item = TRUE
           JOIN assignment_override_students aos
             ON ao.id = aos.assignment_override_id AND aos.user_id = e.user_id AND aos.workflow_state <> 'deleted'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
           UNION
           -- quizzes with course overrides
           SELECT DISTINCT o.id AS quiz_id, e.user_id
           FROM quizzes o
           JOIN user_enr e ON e.course_id = o.context_id
           JOIN assignment_overrides ao
             ON e.course_id = ao.set_id AND ao.set_type = 'Course'
             AND ao.quiz_id = o.id AND ao.workflow_state = 'active'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
         )
         SELECT DISTINCT quiz_id FROM vis_pairs",
    )
    .bind(user_ids)
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

/// Visible discussion topic IDs for students in a course (`DiscussionTopic.visible_ids_by_user` +
/// `UngradedDiscussionVisibleToStudentRepository`).
pub async fn visible_discussion_ids_for_students(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    visible_assignment_ids: &HashSet<i64>,
) -> Result<HashSet<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let mut out: HashSet<i64> = HashSet::new();

    // 1. Graded discussions whose assignment is visible
    if !visible_assignment_ids.is_empty() {
        let asg_vec: Vec<i64> = visible_assignment_ids.iter().copied().collect();
        let graded_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM discussion_topics
             WHERE context_type = 'Course' AND context_id = $1
               AND assignment_id = ANY($2)",
        )
        .bind(course_id)
        .bind(&asg_vec)
        .fetch_all(pool)
        .await?;
        out.extend(graded_ids);
    }

    // 2. Section-specific discussions (`DiscussionTopicSectionVisibility`)
    let sec_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT dt.id
         FROM discussion_topics dt
         JOIN discussion_topic_section_visibilities dtsv
           ON dtsv.discussion_topic_id = dt.id AND dtsv.workflow_state = 'active'
         JOIN enrollments e
           ON e.course_section_id = dtsv.course_section_id
           AND e.course_id = $2 AND e.user_id = ANY($1)
           AND e.workflow_state <> 'deleted'
         WHERE dt.context_type = 'Course' AND dt.context_id = $2",
    )
    .bind(user_ids)
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    out.extend(sec_ids);

    // 3. Ungraded non-section-specific discussions (`UngradedDiscussionVisibleToStudentRepository`)
    let ungraded_ids: Vec<i64> = sqlx::query_scalar(
        "WITH user_enr AS (
           SELECT e.user_id, e.course_id, e.course_section_id
           FROM enrollments e
           WHERE e.course_id = $2 AND e.user_id = ANY($1)
             AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
             AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
         ),
         vis_pairs AS (
           -- discussions visible to everyone
           SELECT DISTINCT o.id AS topic_id, e.user_id
           FROM discussion_topics o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'DiscussionTopic'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           LEFT JOIN assignment_overrides ao
             ON m.id = ao.context_module_id AND ao.workflow_state = 'active'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND o.only_visible_to_overrides = FALSE
             AND (m.id IS NULL OR ao.context_module_id IS NULL)
           UNION
           -- discussions visible to sections
           SELECT DISTINCT o.id AS topic_id, e.user_id
           FROM discussion_topics o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'DiscussionTopic'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           JOIN assignment_overrides ao
             ON e.course_section_id = ao.set_id AND ao.set_type = 'CourseSection'
             AND (ao.discussion_topic_id = o.id OR ao.context_module_id = m.id)
             AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND (m.id IS NOT NULL OR o.only_visible_to_overrides = TRUE)
           EXCEPT
           -- remove unassigned section overrides
           SELECT DISTINCT o.id AS topic_id, e.user_id
           FROM discussion_topics o
           JOIN user_enr e ON e.course_id = o.context_id
           JOIN assignment_overrides ao
             ON e.course_section_id = ao.set_id AND ao.set_type = 'CourseSection'
             AND ao.discussion_topic_id = o.id AND ao.workflow_state = 'active' AND ao.unassign_item = TRUE
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
           UNION
           -- discussions visible to non-collaborative groups
           SELECT DISTINCT o.id AS topic_id, e.user_id
           FROM discussion_topics o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'DiscussionTopic'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           JOIN assignment_overrides ao
             ON (ao.discussion_topic_id = o.id OR ao.context_module_id = m.id)
             AND ao.set_type = 'Group' AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE
           JOIN groups g ON g.id = ao.set_id AND g.non_collaborative = TRUE
           JOIN group_memberships gm
             ON gm.group_id = g.id AND gm.user_id = e.user_id AND gm.workflow_state = 'accepted'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND (m.id IS NOT NULL OR o.only_visible_to_overrides = TRUE)
           EXCEPT
           -- remove unassigned non-collaborative group overrides
           SELECT DISTINCT o.id AS topic_id, e.user_id
           FROM discussion_topics o
           JOIN user_enr e ON e.course_id = o.context_id
           JOIN assignment_overrides ao
             ON ao.discussion_topic_id = o.id AND ao.set_type = 'Group'
             AND ao.workflow_state = 'active' AND ao.unassign_item = TRUE
           JOIN groups g ON g.id = ao.set_id AND g.non_collaborative = TRUE
           JOIN group_memberships gm
             ON gm.group_id = g.id AND gm.user_id = e.user_id AND gm.workflow_state = 'accepted'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
           UNION
           -- discussions with adhoc overrides
           SELECT DISTINCT o.id AS topic_id, e.user_id
           FROM discussion_topics o
           JOIN user_enr e ON e.course_id = o.context_id
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'DiscussionTopic'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           JOIN assignment_overrides ao
             ON (ao.discussion_topic_id = o.id OR ao.context_module_id = m.id)
             AND ao.set_type = 'ADHOC' AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE
           JOIN assignment_override_students aos
             ON ao.id = aos.assignment_override_id AND aos.user_id = e.user_id AND aos.workflow_state <> 'deleted'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND (m.id IS NOT NULL OR o.only_visible_to_overrides = TRUE)
           EXCEPT
           -- remove unassigned adhoc overrides
           SELECT DISTINCT o.id AS topic_id, e.user_id
           FROM discussion_topics o
           JOIN user_enr e ON e.course_id = o.context_id
           JOIN assignment_overrides ao
             ON ao.discussion_topic_id = o.id AND ao.set_type = 'ADHOC'
             AND ao.workflow_state = 'active' AND ao.unassign_item = TRUE
           JOIN assignment_override_students aos
             ON ao.id = aos.assignment_override_id AND aos.user_id = e.user_id AND aos.workflow_state <> 'deleted'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
           UNION
           -- discussions with course overrides
           SELECT DISTINCT o.id AS topic_id, e.user_id
           FROM discussion_topics o
           JOIN user_enr e ON e.course_id = o.context_id
           JOIN assignment_overrides ao
             ON e.course_id = ao.set_id AND ao.set_type = 'Course'
             AND ao.discussion_topic_id = o.id AND ao.workflow_state = 'active'
           WHERE o.context_type = 'Course' AND o.context_id = $2
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
         )
         SELECT DISTINCT vp.topic_id
         FROM vis_pairs vp
         JOIN discussion_topics dt ON dt.id = vp.topic_id
         WHERE dt.assignment_id IS NULL AND dt.is_section_specific = FALSE",
    )
    .bind(user_ids)
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    out.extend(ungraded_ids);

    Ok(out)
}

/// Check if user has any non-deleted enrollment in the course (`Course#includes_user?`).
pub async fn course_includes_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let hit: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM enrollments
         WHERE course_id = $1 AND user_id = $2
           AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(hit.is_some())
}

/// `Course#user_has_been_observer?(user)`
pub async fn course_user_has_been_observer(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let hit: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM enrollments
         WHERE course_id = $1 AND user_id = $2 AND type = 'ObserverEnrollment'
           AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(hit.is_some())
}

/// `ObserverEnrollment.observed_student_ids(course, user)`
pub async fn observed_student_ids(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT associated_user_id FROM enrollments
         WHERE course_id = $1 AND user_id = $2 AND type = 'ObserverEnrollment'
           AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')
           AND associated_user_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Active student enrollments for a user in a course (returns enrollment ids).
pub async fn student_enrollment_ids_for_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM enrollments
         WHERE course_id = $1 AND user_id = $2
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Progressions Queries
// ============================================================================

pub async fn progressions_for_user(
    pool: &PgPool,
    user_id: i64,
    module_ids: &[i64],
) -> Result<Vec<ProgressionRow>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_module_id, user_id, requirements_met, workflow_state,
                created_at, updated_at, collapsed, current_position, completed_at,
                current, lock_version, evaluated_at, incomplete_requirements, root_account_id
         FROM context_module_progressions
         WHERE user_id = $1 AND context_module_id = ANY($2)",
    )
    .bind(user_id)
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

pub async fn progressions_for_modules(
    pool: &PgPool,
    module_ids: &[i64],
) -> Result<Vec<ProgressionRow>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_module_id, user_id, requirements_met, workflow_state,
                created_at, updated_at, collapsed, current_position, completed_at,
                current, lock_version, evaluated_at, incomplete_requirements, root_account_id
         FROM context_module_progressions
         WHERE context_module_id = ANY($1)
         ORDER BY id",
    )
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

pub async fn user_has_any_enrollment_in_course(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let hit: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM enrollments WHERE course_id = $1 AND user_id = $2 LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(hit.is_some())
}

pub async fn user_has_section_limited_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let hit: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM enrollments
         WHERE course_id = $1 AND user_id = $2
           AND workflow_state <> 'deleted'
           AND limit_privileges_to_course_section = TRUE
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(hit.is_some())
}

pub async fn user_all_enrollments_completed_in_course(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT COALESCE(es.state, e.workflow_state)
         FROM enrollments e
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.user_id = $2",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(!rows.is_empty() && rows.iter().all(|(s,)| s == "completed"))
}

// ============================================================================
// Content Metadata Queries (WikiPage, Attachment, Quiz, Discussion, Tool, etc.)
// ============================================================================

pub async fn wiki_pages_meta(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, WikiPageMeta>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<WikiPageMeta> = sqlx::query_as(
        "SELECT wp.id, wp.url, wp.title, wp.workflow_state, wp.wiki_id, wp.publish_at, wp.todo_date,
                wp.unlock_at, wp.lock_at, wp.assignment_id, wp.could_be_locked,
                wp.only_visible_to_overrides, wp.current_lookup_id, wpl.slug AS lookup_slug,
                ARRAY(SELECT COALESCE(cm.workflow_state, 'deleted') FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'WikiPage' AND t.content_id = wp.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_states,
                ARRAY(SELECT cm.unlock_at FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'WikiPage' AND t.content_id = wp.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_unlocks,
                ARRAY(SELECT COALESCE(btrim(cm.prerequisites, E' \n\r\t'), '') NOT IN ('', '--- []')
                             OR (COALESCE(cm.require_sequential_progress, false)
                                 AND COALESCE(btrim(cm.completion_requirements, E' \n\r\t'), '') NOT IN ('', '--- []')) FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'WikiPage' AND t.content_id = wp.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_gated,
                ARRAY(SELECT COALESCE(t.context_module_id, 0) FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'WikiPage' AND t.content_id = wp.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_ids,
                ARRAY(SELECT t.position FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'WikiPage' AND t.content_id = wp.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_positions
         FROM wiki_pages wp
         LEFT JOIN wiki_page_lookups wpl ON wpl.id = wp.current_lookup_id
         WHERE wp.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

pub async fn wiki_front_page_urls(
    pool: &PgPool,
    wiki_ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    if wiki_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, COALESCE(front_page_url, 'front-page')
         FROM wikis
         WHERE id = ANY($1) AND COALESCE(has_no_front_page, FALSE) = FALSE",
    )
    .bind(wiki_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn wiki_page_id_by_url(
    pool: &PgPool,
    wiki_id: i64,
    url: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM wiki_pages
         WHERE wiki_id = $1 AND url = $2 AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(wiki_id)
    .bind(url)
    .fetch_optional(pool)
    .await
}

pub async fn wiki_page_id_by_lookup_slug(
    pool: &PgPool,
    course_id: i64,
    slug: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT wpl.wiki_page_id
         FROM wiki_page_lookups wpl
         JOIN wiki_pages wp ON wp.id = wpl.wiki_page_id
         WHERE wpl.context_type = 'Course' AND wpl.context_id = $1
           AND wpl.slug = $2 AND wp.workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(course_id)
    .bind(slug)
    .fetch_optional(pool)
    .await
}

pub async fn attachments_meta(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, AttachmentMeta>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<AttachmentMeta> = sqlx::query_as(
        "SELECT id, display_name, filename, content_type, file_state, locked,
                unlock_at, lock_at, visibility_level, folder_id,
                usage_rights_id, workflow_state, uuid, context_id, context_type,
                (SELECT json_build_object('id', u.id, 'context_id', u.context_id,
                                          'context_type', u.context_type,
                                          'use_justification', u.use_justification,
                                          'license', u.license, 'legal_copyright', u.legal_copyright)::text
                 FROM usage_rights u WHERE u.id = attachments.usage_rights_id) AS usage_rights_json,
                could_be_locked,
                (SELECT th.id FROM thumbnails th
                 WHERE th.parent_id = attachments.id AND th.thumbnail = 'thumb' ORDER BY th.id LIMIT 1) AS thumb_id,
                (SELECT th.uuid FROM thumbnails th
                 WHERE th.parent_id = attachments.id AND th.thumbnail = 'thumb' ORDER BY th.id LIMIT 1) AS thumb_uuid,
                (SELECT mo.media_id FROM media_objects mo WHERE mo.attachment_id = attachments.id
                 ORDER BY mo.id LIMIT 1) AS media_id,
                (WITH RECURSIVE ch AS (
                   SELECT f.id, f.parent_folder_id, f.locked, f.lock_at, f.unlock_at, f.workflow_state, 0 AS depth
                   FROM folders f WHERE f.id = attachments.folder_id
                   UNION ALL
                   SELECT p.id, p.parent_folder_id, p.locked, p.lock_at, p.unlock_at, p.workflow_state, ch.depth + 1
                   FROM folders p JOIN ch ON p.id = ch.parent_folder_id WHERE ch.depth < 50)
                 SELECT json_agg(json_build_object('locked', locked, 'lock_at', lock_at, 'unlock_at', unlock_at,
                                                   'workflow_state', workflow_state) ORDER BY depth)::text FROM ch)
                  AS folder_chain_json,
                ARRAY(SELECT COALESCE(cm.workflow_state, 'deleted') FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'Attachment' AND t.content_id = attachments.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_states,
                ARRAY(SELECT cm.unlock_at FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'Attachment' AND t.content_id = attachments.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_unlocks,
                ARRAY(SELECT COALESCE(btrim(cm.prerequisites, E' \n\r\t'), '') NOT IN ('', '--- []')
                             OR (COALESCE(cm.require_sequential_progress, false)
                                 AND COALESCE(btrim(cm.completion_requirements, E' \n\r\t'), '') NOT IN ('', '--- []'))
                      FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'Attachment' AND t.content_id = attachments.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_gated,
                ARRAY(SELECT COALESCE(t.context_module_id, 0) FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'Attachment' AND t.content_id = attachments.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_ids,
                ARRAY(SELECT t.position FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'Attachment' AND t.content_id = attachments.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_positions
         FROM attachments WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

pub async fn quizzes_meta(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, QuizMeta>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<QuizMeta> = sqlx::query_as(
        "SELECT q.id, q.title, q.assignment_id, q.workflow_state, q.quiz_type, q.points_possible,
                q.due_at, q.unlock_at, q.lock_at, q.only_visible_to_overrides, q.could_be_locked,
                EXISTS (SELECT 1 FROM assignment_overrides o
                        WHERE o.workflow_state = 'active'
                          AND (o.quiz_id = q.id OR (q.assignment_id IS NOT NULL
                                                    AND o.assignment_id = q.assignment_id)))
                  AS has_active_overrides,
                EXISTS (SELECT 1 FROM quiz_submissions qs
                        WHERE qs.quiz_id = q.id AND qs.manually_unlocked) AS any_manually_unlocked,
                ARRAY(SELECT qs.user_id FROM quiz_submissions qs
                      WHERE qs.quiz_id = q.id AND qs.manually_unlocked AND qs.user_id IS NOT NULL)
                  AS manually_unlocked_user_ids,
                a.could_be_locked AS assignment_could_be_locked,
                a.unlock_at AS assignment_unlock_at, a.lock_at AS assignment_lock_at,
                EXISTS (SELECT 1 FROM content_tags at
                        WHERE at.content_type = 'Assignment' AND at.content_id = q.assignment_id
                          AND at.tag_type = 'context_module' AND at.workflow_state <> 'deleted')
                  AS assignment_has_module_tags,
                ARRAY(SELECT COALESCE(cm.workflow_state, 'deleted') FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'Quizzes::Quiz' AND t.content_id = q.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_states,
                ARRAY(SELECT cm.unlock_at FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'Quizzes::Quiz' AND t.content_id = q.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_unlocks,
                ARRAY(SELECT COALESCE(btrim(cm.prerequisites, E' \n\r\t'), '') NOT IN ('', '--- []')
                             OR (COALESCE(cm.require_sequential_progress, false)
                                 AND COALESCE(btrim(cm.completion_requirements, E' \n\r\t'), '') NOT IN ('', '--- []'))
                      FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'Quizzes::Quiz' AND t.content_id = q.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_gated,
                ARRAY(SELECT COALESCE(t.context_module_id, 0) FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'Quizzes::Quiz' AND t.content_id = q.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_ids,
                ARRAY(SELECT t.position FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'Quizzes::Quiz' AND t.content_id = q.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_positions
         FROM quizzes q LEFT JOIN assignments a ON a.id = q.assignment_id
         WHERE q.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

pub async fn discussions_meta(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, DiscussionMeta>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<DiscussionMeta> = sqlx::query_as(
        "SELECT id, title, assignment_id, workflow_state, group_category_id, todo_date,
                delayed_post_at, lock_at, reply_to_entry_required_count, could_be_locked,
                unlock_at, locked, root_topic_id,
                EXISTS (SELECT 1 FROM assignment_overrides o
                        WHERE o.discussion_topic_id = discussion_topics.id
                          AND o.workflow_state = 'active') AS has_active_overrides,
                ARRAY(SELECT COALESCE(cm.workflow_state, 'deleted') FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'DiscussionTopic' AND t.content_id = discussion_topics.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_states,
                ARRAY(SELECT cm.unlock_at FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'DiscussionTopic' AND t.content_id = discussion_topics.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_unlocks,
                ARRAY(SELECT COALESCE(btrim(cm.prerequisites, E' \n\r\t'), '') NOT IN ('', '--- []')
                             OR (COALESCE(cm.require_sequential_progress, false)
                                 AND COALESCE(btrim(cm.completion_requirements, E' \n\r\t'), '') NOT IN ('', '--- []'))
                      FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'DiscussionTopic' AND t.content_id = discussion_topics.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_gated,
                ARRAY(SELECT COALESCE(t.context_module_id, 0) FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'DiscussionTopic' AND t.content_id = discussion_topics.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_module_ids,
                ARRAY(SELECT t.position FROM content_tags t LEFT JOIN context_modules cm ON cm.id = t.context_module_id
                       WHERE t.content_type = 'DiscussionTopic' AND t.content_id = discussion_topics.id AND t.tag_type = 'context_module'
                         AND t.workflow_state <> 'deleted' ORDER BY t.id) AS tag_positions
         FROM discussion_topics WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

pub async fn external_tools_meta(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, ExternalToolMeta>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<ExternalToolMeta> = sqlx::query_as(
        "SELECT id, tool_id, url, name, workflow_state
         FROM context_external_tools WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

pub async fn assignments_basic_meta(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, AssignmentBasicMeta>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<AssignmentBasicMeta> = sqlx::query_as(
        "SELECT a.id, a.context_id, a.title, a.submission_types, a.workflow_state,
                a.points_possible, a.due_at, a.unlock_at, a.lock_at,
                a.only_visible_to_overrides, a.peer_reviews,
                EXISTS (
                  SELECT 1 FROM assignments sub
                  WHERE sub.parent_assignment_id = a.id AND sub.workflow_state <> 'deleted'
                    AND sub.type = 'SubAssignment'
                ) AS has_sub_assignments,
                a.parent_assignment_id, a.sub_assignment_tag, a.peer_review_count,
                (
                  a.submission_types = 'external_tool'
                  AND EXISTS (
                    SELECT 1 FROM content_tags ct
                    JOIN context_external_tools cet ON cet.id = ct.content_id
                    WHERE ct.context_type = 'Assignment' AND ct.context_id = a.id
                      AND ct.content_type = 'ContextExternalTool' AND ct.workflow_state <> 'deleted'
                      AND cet.tool_id = 'Quizzes 2'
                  )
                ) AS quiz_lti
         FROM assignments a WHERE a.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

/// Assignment IDs with student submissions (matching `Assignment.assignment_ids_with_submissions`).
pub async fn assignment_ids_with_submissions(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let out: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT s.assignment_id
         FROM submissions s
         WHERE s.assignment_id = ANY($1)
           AND s.workflow_state <> 'deleted'
           AND s.submission_type IS NOT NULL",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    let sub_parents: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT a.parent_assignment_id
         FROM assignments a
         JOIN submissions s ON s.assignment_id = a.id
         WHERE a.parent_assignment_id = ANY($1)
           AND a.workflow_state <> 'deleted'
           AND COALESCE(a.\"type\", '') <> 'PeerReviewSubAssignment'
           AND s.workflow_state <> 'deleted'
           AND (s.submitted_at IS NOT NULL OR s.grade IS NOT NULL OR s.excused IS TRUE
                OR s.submission_type IS NOT NULL OR s.workflow_state NOT IN ('unsubmitted', 'deleted'))",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(out.into_iter().chain(sub_parents).collect())
}

pub async fn quiz_ids_with_submissions(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let out: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT qs.quiz_id
         FROM quiz_submissions qs
         WHERE qs.quiz_id = ANY($1)
           AND qs.workflow_state <> 'settings_only'
           AND qs.user_id IS NOT NULL",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(out.into_iter().collect())
}

pub async fn discussion_ids_with_student_entries(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let out: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT COALESCE(dt.root_topic_id, dt.id)
         FROM discussion_entries de
         JOIN discussion_topics dt ON dt.id = de.discussion_topic_id
         WHERE (dt.id = ANY($2) OR dt.root_topic_id = ANY($2))
           AND de.workflow_state <> 'deleted'
           AND EXISTS (
             SELECT 1 FROM enrollments e
             WHERE e.course_id = $1 AND e.user_id = de.user_id
               AND e.type = 'StudentEnrollment' AND e.workflow_state <> 'deleted'
           )",
    )
    .bind(course_id)
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(out.into_iter().collect())
}

pub async fn estimated_durations_batch(
    pool: &PgPool,
    tag_ids: &[i64],
    assignment_ids: &[i64],
    attachment_ids: &[i64],
    wiki_page_ids: &[i64],
    discussion_ids: &[i64],
    quiz_ids: &[i64],
) -> Result<Vec<EstimatedDurationRow>, sqlx::Error> {
    if tag_ids.is_empty()
        && assignment_ids.is_empty()
        && attachment_ids.is_empty()
        && wiki_page_ids.is_empty()
        && discussion_ids.is_empty()
        && quiz_ids.is_empty()
    {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id,
                (EXTRACT(EPOCH FROM duration)
                 - EXTRACT(YEAR FROM duration) * 648
                 + EXTRACT(MONTH FROM duration) * 37746)::bigint AS duration_secs,
                content_tag_id, assignment_id, attachment_id, quiz_id, wiki_page_id, discussion_topic_id
         FROM estimated_durations
         WHERE content_tag_id = ANY($1)
            OR assignment_id = ANY($2)
            OR attachment_id = ANY($3)
            OR wiki_page_id = ANY($4)
            OR discussion_topic_id = ANY($5)
            OR quiz_id = ANY($6)",
    )
    .bind(tag_ids)
    .bind(assignment_ids)
    .bind(attachment_ids)
    .bind(wiki_page_ids)
    .bind(discussion_ids)
    .bind(quiz_ids)
    .fetch_all(pool)
    .await
}

/// Submitted assignment IDs for a user (`Submission.having_submission`).
pub async fn submitted_assignment_ids_for_user(
    pool: &PgPool,
    user_id: i64,
    assignment_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let out: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT assignment_id FROM submissions
         WHERE user_id = $1 AND assignment_id = ANY($2)
           AND workflow_state <> 'deleted'
           AND (submitted_at IS NOT NULL OR submission_type IS NOT NULL)",
    )
    .bind(user_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?;
    Ok(out.into_iter().collect())
}

pub async fn excused_assignment_ids_for_user(
    pool: &PgPool,
    user_id: i64,
    assignment_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let out: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT assignment_id FROM submissions
         WHERE user_id = $1 AND assignment_id = ANY($2)
           AND excused IS TRUE",
    )
    .bind(user_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?;
    Ok(out.into_iter().collect())
}

pub async fn submitted_quiz_ids_for_user(
    pool: &PgPool,
    user_id: i64,
    quiz_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if quiz_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let out: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT quiz_id FROM quiz_submissions
         WHERE user_id = $1 AND quiz_id = ANY($2)
           AND workflow_state IN ('complete', 'pending_review')",
    )
    .bind(user_id)
    .bind(quiz_ids)
    .fetch_all(pool)
    .await?;
    Ok(out.into_iter().collect())
}

/// Active `assignment_overrides` for a set of assignments or quizzes (count per id).
pub async fn override_counts_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT assignment_id, COUNT(*)
         FROM assignment_overrides
         WHERE assignment_id = ANY($1) AND workflow_state = 'active'
         GROUP BY assignment_id",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn override_counts_for_quizzes(
    pool: &PgPool,
    quiz_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if quiz_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT quiz_id, COUNT(*)
         FROM assignment_overrides
         WHERE quiz_id = ANY($1) AND workflow_state = 'active'
         GROUP BY quiz_id",
    )
    .bind(quiz_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn assignment_external_data(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT context_id, external_data::text
         FROM content_tags
         WHERE context_type = 'Assignment' AND context_id = ANY($1)
           AND workflow_state <> 'deleted'
           AND external_data IS NOT NULL",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

// ============================================================================
// Master Courses (Blueprint) Queries
// ============================================================================

pub async fn is_master_course(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let hit: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM master_courses_master_templates
         WHERE course_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(hit.is_some())
}

pub async fn is_child_course(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let hit: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM master_courses_child_subscriptions
         WHERE child_course_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(hit.is_some())
}

pub async fn fetch_module_item_restrictions_for_child(
    pool: &PgPool,
    item_ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if item_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ct.id, mct.restrictions
         FROM master_courses_master_content_tags mct
         INNER JOIN master_courses_child_content_tags cct
           ON mct.migration_id = cct.migration_id
         INNER JOIN content_tags ct
           ON cct.content_type = ct.content_type AND cct.content_id = ct.content_id
         WHERE ct.id = ANY($1)",
    )
    .bind(item_ids)
    .fetch_all(pool)
    .await
}

pub async fn fetch_module_item_restrictions_for_master(
    pool: &PgPool,
    item_ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if item_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ct.id, mct.restrictions
         FROM master_courses_master_content_tags mct
         INNER JOIN content_tags ct
           ON mct.content_type = ct.content_type AND mct.content_id = ct.content_id
         WHERE ct.id = ANY($1)",
    )
    .bind(item_ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Module Assignment Overrides Queries
// ============================================================================

pub async fn module_overrides_active(
    pool: &PgPool,
    module_id: i64,
) -> Result<Vec<ModuleOverrideRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_module_id, title, set_type, set_id, workflow_state
         FROM assignment_overrides
         WHERE context_module_id = $1 AND workflow_state = 'active'
         ORDER BY id",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await
}

pub async fn override_students_for_overrides(
    pool: &PgPool,
    override_ids: &[i64],
) -> Result<HashMap<i64, Vec<i64>>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT assignment_override_id, user_id
         FROM assignment_override_students
         WHERE assignment_override_id = ANY($1) AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(override_ids)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
    for (oid, uid) in rows {
        map.entry(oid).or_default().push(uid);
    }
    Ok(map)
}

pub async fn section_names_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, name FROM course_sections WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().collect())
}

pub async fn group_non_collaborative_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, bool>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, bool)> =
        sqlx::query_as("SELECT id, non_collaborative FROM groups WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().collect())
}

pub async fn user_names_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, Option<String>>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, Option<String>)> =
        sqlx::query_as("SELECT id, name FROM users WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().collect())
}

/// Active student user_ids visible to viewer in a course (for override student visibility).
pub async fn course_student_user_ids(
    pool: &PgPool,
    course_id: i64,
    limit_to_sections: Option<&[i64]>,
) -> Result<HashSet<i64>, sqlx::Error> {
    let ids: Vec<i64> = if let Some(secs) = limit_to_sections {
        sqlx::query_scalar(
            "SELECT DISTINCT user_id FROM enrollments
             WHERE course_id = $1 AND course_section_id = ANY($2)
               AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')",
        )
        .bind(course_id)
        .bind(secs)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT DISTINCT user_id FROM enrollments
             WHERE course_id = $1
               AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?
    };
    Ok(ids.into_iter().collect())
}

// ============================================================================
// Conditional Release (Mastery Paths) Queries
// ============================================================================

pub async fn conditional_release_rules_for_course(
    pool: &PgPool,
    course_id: i64,
    trigger_assignment_id: Option<i64>,
) -> Result<Vec<ConditionalReleaseRuleRow>, sqlx::Error> {
    if let Some(tid) = trigger_assignment_id {
        sqlx::query_as(
            "SELECT id, course_id, trigger_assignment_id, created_at, updated_at
             FROM conditional_release_rules
             WHERE course_id = $1 AND deleted_at IS NULL AND trigger_assignment_id = $2
             ORDER BY id",
        )
        .bind(course_id)
        .bind(tid)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, course_id, trigger_assignment_id, created_at, updated_at
             FROM conditional_release_rules
             WHERE course_id = $1 AND deleted_at IS NULL
             ORDER BY id",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await
    }
}

pub async fn conditional_release_rule_by_id(
    pool: &PgPool,
    course_id: i64,
    rule_id: i64,
) -> Result<Option<ConditionalReleaseRuleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, trigger_assignment_id, created_at, updated_at
         FROM conditional_release_rules
         WHERE course_id = $1 AND id = $2 AND deleted_at IS NULL",
    )
    .bind(course_id)
    .bind(rule_id)
    .fetch_optional(pool)
    .await
}

pub async fn scoring_ranges_for_rules(
    pool: &PgPool,
    rule_ids: &[i64],
) -> Result<Vec<ScoringRangeRow>, sqlx::Error> {
    if rule_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, rule_id, lower_bound::float8, upper_bound::float8, position, created_at, updated_at
         FROM conditional_release_scoring_ranges
         WHERE rule_id = ANY($1) AND deleted_at IS NULL
         ORDER BY position ASC, id ASC",
    )
    .bind(rule_ids)
    .fetch_all(pool)
    .await
}

pub async fn assignment_sets_for_ranges(
    pool: &PgPool,
    range_ids: &[i64],
) -> Result<Vec<AssignmentSetRow>, sqlx::Error> {
    if range_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, scoring_range_id, position, created_at, updated_at
         FROM conditional_release_assignment_sets
         WHERE scoring_range_id = ANY($1) AND deleted_at IS NULL
         ORDER BY position ASC, id ASC",
    )
    .bind(range_ids)
    .fetch_all(pool)
    .await
}

pub async fn assignment_set_assocs_for_sets(
    pool: &PgPool,
    set_ids: &[i64],
) -> Result<Vec<AssignmentSetAssocRow>, sqlx::Error> {
    if set_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_set_id, assignment_id, position, created_at, updated_at
         FROM conditional_release_assignment_set_associations
         WHERE assignment_set_id = ANY($1) AND deleted_at IS NULL
         ORDER BY position ASC, id ASC",
    )
    .bind(set_ids)
    .fetch_all(pool)
    .await
}

pub async fn conditional_release_rule_count_for_course(
    pool: &PgPool,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM conditional_release_rules
         WHERE course_id = $1 AND deleted_at IS NULL",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

// ============================================================================
// Write Queries
// ============================================================================

pub async fn touch_course(
    pool: &PgPool,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(scope.stored(course_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn touch_context_modules(
    pool: &PgPool,
    module_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_any(pool, module_ids).await?;    sqlx::query("UPDATE context_modules SET updated_at = $1 WHERE id = ANY($2)")
        .bind(now)
        .bind(scope.stored_slice(module_ids)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn max_module_position(pool: &PgPool, course_id: i64) -> Result<i32, sqlx::Error> {
    let max: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(max.unwrap_or(0))
}

pub async fn max_tag_position(pool: &PgPool, module_id: i64) -> Result<i32, sqlx::Error> {
    let max: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM content_tags
         WHERE context_module_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(module_id)
    .fetch_one(pool)
    .await?;
    Ok(max.unwrap_or(0))
}

pub async fn insert_context_module(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    name: Option<&str>,
    position: i32,
    unlock_at: Option<crate::civil_date::WideTime>,
    require_sequential_progress: Option<bool>,
    prerequisites: Option<&str>,
    completion_requirements: Option<&str>,
    completion_events: Option<&str>,
    requirement_count: Option<i32>,
    now: NaiveDateTime,
) -> Result<ContextModuleRow, sqlx::Error> {
    insert_context_module_with_state(
        pool, course_id, root_account_id, name, position, unlock_at, require_sequential_progress,
        prerequisites, completion_requirements, completion_events, requirement_count, "unpublished", now,
    ).await
}

/// The API and web controllers override the model's initial active state.
pub async fn insert_context_module_with_state(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    name: Option<&str>,
    position: i32,
    unlock_at: Option<crate::civil_date::WideTime>,
    require_sequential_progress: Option<bool>,
    prerequisites: Option<&str>,
    completion_requirements: Option<&str>,
    completion_events: Option<&str>,
    requirement_count: Option<i32>,
    state: &str,
    now: NaiveDateTime,
) -> Result<ContextModuleRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let mut __res: ContextModuleRow = {
    sqlx::query_as(
        "INSERT INTO context_modules
         (context_id, context_type, root_account_id, name, position, unlock_at,
          require_sequential_progress, prerequisites, completion_requirements,
          completion_events, requirement_count, workflow_state, created_at, updated_at)
         VALUES ($1, 'Course', $2, $3, $4, $5, $6, $7, $8, $9, $10, $12, $11, $11)
         RETURNING id, context_id, context_type, name, position, prerequisites,
                   completion_requirements, created_at, updated_at, workflow_state, deleted_at,
                   unlock_at, require_sequential_progress, completion_events, requirement_count,
                   root_account_id",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(name)
    .bind(position)
    .bind(unlock_at)
    .bind(require_sequential_progress)
    .bind(prerequisites)
    .bind(completion_requirements)
    .bind(completion_events)
    .bind(requirement_count)
    .bind(now)
    .bind(state)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_progression_collapsed(
    pool: &PgPool,
    progression_id: i64,
    collapsed: bool,
    now: NaiveDateTime,
) -> Result<ProgressionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, progression_id).await?;
    let mut __res: ProgressionRow = {
    sqlx::query_as(
        "UPDATE context_module_progressions
         SET collapsed = $1, updated_at = $2, lock_version = lock_version + 1
         WHERE id = $3
         RETURNING id, context_module_id, user_id, requirements_met, workflow_state,
                   created_at, updated_at, collapsed, current_position, completed_at,
                   current, lock_version, evaluated_at, incomplete_requirements, root_account_id",
    )
    .bind(collapsed)
    .bind(now)
    .bind(scope.stored(progression_id)?)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_module_id = scope.returned_opt(__res.context_module_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

// write-safety: `user.touch`; Rails' rerun touches it again
pub async fn touch_user(pool: &PgPool, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query("UPDATE users SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(scope.stored(user_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn has_active_progressions_for_module(
    pool: &PgPool,
    module_id: i64,
) -> Result<bool, sqlx::Error> {
    let hit: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM context_module_progressions
         WHERE context_module_id = $1 AND current = TRUE LIMIT 1",
    )
    .bind(module_id)
    .fetch_optional(pool)
    .await?;
    Ok(hit.is_some())
}

pub async fn soft_delete_conditional_release_rule(
    pool: &PgPool,
    rule_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, rule_id).await?;
    sqlx::query(
        "UPDATE conditional_release_rules SET deleted_at = $1, updated_at = $1 WHERE id = $2",
    )
    .bind(now)
    .bind(scope.stored(rule_id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE conditional_release_scoring_ranges SET deleted_at = $1, updated_at = $1
         WHERE rule_id = $2 AND deleted_at IS NULL",
    )
    .bind(now)
    .bind(scope.stored(rule_id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE conditional_release_assignment_sets SET deleted_at = $1, updated_at = $1
         WHERE scoring_range_id IN (
           SELECT id FROM conditional_release_scoring_ranges WHERE rule_id = $2
         ) AND deleted_at IS NULL",
    )
    .bind(now)
    .bind(scope.stored(rule_id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE conditional_release_assignment_set_associations SET deleted_at = $1, updated_at = $1
         WHERE assignment_set_id IN (
           SELECT s.id FROM conditional_release_assignment_sets s
           JOIN conditional_release_scoring_ranges sr ON sr.id = s.scoring_range_id
           WHERE sr.rule_id = $2
         ) AND deleted_at IS NULL",
    )
    .bind(now)
    .bind(scope.stored(rule_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `AssetUserAccess.log` upsert (`log_api_asset_access`).
#[allow(clippy::too_many_arguments)]
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_asset_access(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_category: &str,
    asset_group_code: &str,
    display_name: Option<&str>,
    membership_type: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pool = pool.clone();
    let context_type = context_type.to_owned();
    let asset_code = asset_code.to_owned();
    let asset_category = asset_category.to_owned();
    let asset_group_code = asset_group_code.to_owned();
    let display_name = display_name.map(str::to_owned);
    let membership_type = membership_type.map(str::to_owned);
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let context_type = context_type.as_str();
        let asset_code = crate::asset_access::local_asset_code(&asset_code);
        let asset_code = asset_code.as_str();
        let asset_category = asset_category.as_str();
        let asset_group_code = asset_group_code.as_str();
        let display_name = display_name.as_deref();
        let membership_type = membership_type.as_deref();
        let existing: Option<(i64, Option<f64>)> = sqlx::query_as(
            "SELECT id, view_score FROM asset_user_accesses \
             WHERE user_id = $1 AND context_id = $2 AND context_type = $3 AND asset_code = $4 \
             ORDER BY id ASC LIMIT 1",
        )
        .bind(user_id)
        .bind(context_id)
        .bind(context_type)
        .bind(asset_code)
        .fetch_optional(pool)
        .await?;

        if let Some((id, view_score)) = existing {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query(
                "UPDATE asset_user_accesses \
                 SET view_score = $2, last_access = $3, updated_at = $3, \
                     membership_type = COALESCE(membership_type, $4) \
                 WHERE id = $1",
            )
            .bind(id)
            .bind(view_score.unwrap_or(0.0) + 1.0)
            .bind(now)
            .bind(membership_type)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok(__r) }
            .map(|_| crate::asset_access::record(id, false))
        } else {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query_scalar::<_, i64>(
                "INSERT INTO asset_user_accesses \
                 (asset_code, asset_group_code, user_id, context_id, context_type, \
                  last_access, created_at, updated_at, asset_category, view_score, \
                  action_level, display_name, membership_type, root_account_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $6, $6, $7, 1.0, 'view', $8, $9, $10) RETURNING id",
            )
            .bind(asset_code)
            .bind(asset_group_code)
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(context_id)?)
            .bind(context_type)
            .bind(now)
            .bind(asset_category)
            .bind(crate::asset_access::display_name(asset_code, crate::asset_access::default_shard_display_name(context_id, display_name)))
            .bind(membership_type)
            .bind(scope.stored(root_account_id)?)
            .fetch_one(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok(__r) }
            .map(|id| crate::asset_access::record(id, false))
        }
    })
    .await
}

pub async fn user_course_membership_type(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT type FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND workflow_state IN ('active', 'completed', 'invited', 'creation_pending') \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map(|o| o.flatten())
}

/// Returns `(assignment_ids, auditable_assignment_ids, has_sub_assignments)` for `ContextModule#current_items_with_assignment`.
pub async fn module_assignment_ids_for_slm(
    pool: &PgPool,
    module_id: i64,
) -> Result<(Vec<i64>, Vec<i64>, bool), sqlx::Error> {
    let direct: Vec<i64> = sqlx::query_scalar(
        "SELECT a.id FROM assignments a \
         WHERE a.workflow_state <> 'deleted' \
           AND a.id IN ( \
             SELECT content_id FROM content_tags \
             WHERE context_module_id = $1 AND workflow_state <> 'deleted' AND content_type = 'Assignment' AND content_id IS NOT NULL \
           )",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await?;

    let from_disc: Vec<i64> = sqlx::query_scalar(
        "SELECT a.id FROM assignments a \
         WHERE a.workflow_state <> 'deleted' \
           AND a.id IN ( \
             SELECT dt.assignment_id FROM discussion_topics dt \
             WHERE dt.workflow_state <> 'deleted' AND dt.assignment_id IS NOT NULL \
               AND dt.id IN ( \
                 SELECT content_id FROM content_tags \
                 WHERE context_module_id = $1 AND workflow_state <> 'deleted' AND content_type = 'DiscussionTopic' AND content_id IS NOT NULL \
               ) \
           )",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await?;

    let from_quiz: Vec<i64> = sqlx::query_scalar(
        "SELECT a.id FROM assignments a \
         WHERE a.workflow_state <> 'deleted' \
           AND a.id IN ( \
             SELECT q.assignment_id FROM quizzes q \
             WHERE q.workflow_state <> 'deleted' AND q.assignment_id IS NOT NULL \
               AND q.id IN ( \
                 SELECT content_id FROM content_tags \
                 WHERE context_module_id = $1 AND workflow_state <> 'deleted' AND content_type = 'Quizzes::Quiz' AND content_id IS NOT NULL \
               ) \
           )",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await?;

    let all_ids = uniq_i64(direct.into_iter().chain(from_disc).chain(from_quiz));
    if all_ids.is_empty() {
        return Ok((vec![], vec![], false));
    }
    let auditable: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM assignments \
         WHERE id = ANY($1) AND workflow_state = 'published' AND grading_type <> 'not_graded'",
    )
    .bind(&all_ids)
    .fetch_all(pool)
    .await?;
    let has_subs: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assignments WHERE id = ANY($1) AND has_sub_assignments = TRUE)",
    )
    .bind(&all_ids)
    .fetch_one(pool)
    .await?;
    Ok((all_ids, auditable, has_subs))
}

pub async fn module_has_active_overrides(
    pool: &PgPool,
    module_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assignment_overrides WHERE context_module_id = $1 AND workflow_state = 'active')",
    )
    .bind(module_id)
    .fetch_one(pool)
    .await
}

pub async fn module_has_unlocked_progressions(
    pool: &PgPool,
    module_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM context_module_progressions \
            WHERE context_module_id = ANY($1) AND workflow_state <> 'locked' \
         )",
    )
    .bind(module_ids)
    .fetch_one(pool)
    .await
}

pub async fn relock_module_progressions(
    conn: &mut sqlx::PgConnection,
    module_id: i64,
) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE context_module_progressions \
         SET workflow_state = 'locked', lock_version = lock_version + 1, current = FALSE \
         WHERE context_module_id = $1 AND workflow_state <> 'locked'",
    )
    .bind(module_id)
    .execute(conn)
    .await?;
    Ok(res.rows_affected())
}

pub async fn soft_delete_context_module(
    conn: &mut sqlx::PgConnection,
    module_id: i64,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<ContextModuleRow, sqlx::Error> {
    sqlx::query(
        "UPDATE content_tags \
         SET workflow_state = 'deleted', updated_at = $2 \
         WHERE context_module_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(module_id)
    .bind(now)
    .execute(&mut *conn)
    .await?;

    let row: ContextModuleRow = sqlx::query_as(
        "UPDATE context_modules \
         SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2 \
         WHERE id = $1 \
         RETURNING id, context_id, context_type, name, position, prerequisites, \
                   completion_requirements, created_at, updated_at, workflow_state, deleted_at, \
                   unlock_at, require_sequential_progress, completion_events, requirement_count, \
                   root_account_id",
    )
    .bind(module_id)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;

    sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(course_id)
        .execute(&mut *conn)
        .await?;

    Ok(row)
}

pub async fn downstream_modules(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    position: i32,
) -> Result<Vec<ContextModuleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, name, position, prerequisites, \
                completion_requirements, created_at, updated_at, workflow_state, deleted_at, \
                unlock_at, require_sequential_progress, completion_events, requirement_count, \
                root_account_id \
         FROM context_modules \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND workflow_state <> 'deleted' AND COALESCE(position, 0) > $2 \
         ORDER BY position ASC, id ASC",
    )
    .bind(course_id)
    .bind(position)
    .fetch_all(conn)
    .await
}

pub async fn update_module_prerequisites_yaml(
    conn: &mut sqlx::PgConnection,
    module_id: i64,
    prereqs_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE context_modules SET prerequisites = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(module_id)
    .bind(prereqs_yaml)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn update_module_workflow_state(
    conn: &mut sqlx::PgConnection,
    module_id: i64,
    state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE context_modules SET workflow_state = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(module_id)
    .bind(state)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn touch_course_conn(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(course_id)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn module_non_deleted_tags(
    pool: &PgPool,
    module_id: i64,
) -> Result<Vec<ContentTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content_id, content_type, context_id, context_type, title, tag, url, \
                created_at, updated_at, comments, tag_type, context_module_id, position, indent, \
                learning_outcome_id, context_code, workflow_state, associated_asset_id, \
                associated_asset_type, new_tab, link_settings::text AS link_settings, \
                root_account_id, external_data::text AS external_data \
         FROM content_tags \
         WHERE context_module_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY position ASC, id ASC",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await
}

/// `ContextModule#content_tags` (`order("content_tags.position, content_tags.title")`, deleted included).
pub async fn module_all_tags_ordered(
    pool: &PgPool,
    module_id: i64,
) -> Result<Vec<ContentTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content_id, content_type, context_id, context_type, title, tag, url, \
                created_at, updated_at, comments, tag_type, context_module_id, position, indent, \
                learning_outcome_id, context_code, workflow_state, associated_asset_id, \
                associated_asset_type, new_tab, link_settings::text AS link_settings, \
                root_account_id, external_data::text AS external_data \
         FROM content_tags \
         WHERE context_module_id = $1 \
         ORDER BY content_tags.position, content_tags.title",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await
}

pub async fn modules_have_active_overrides(
    pool: &PgPool,
    module_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assignment_overrides \
         WHERE context_module_id = ANY($1) AND workflow_state = 'active')",
    )
    .bind(module_ids)
    .fetch_one(pool)
    .await
}

pub async fn update_tag_position_and_module(
    pool: &PgPool,
    tag_id: i64,
    position: i32,
    module_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, module_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE content_tags SET position = $2, context_module_id = $3, updated_at = $4 \
         WHERE id = $1",
    )
    .bind(scope.stored(tag_id)?)
    .bind(position)
    .bind(scope.stored(module_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `klass.where(id:).update_all(could_be_locked: true)` for one asset table.
pub async fn mark_could_be_locked(
    pool: &PgPool,
    table: &str,
    ids: &[i64],
) -> Result<(), sqlx::Error> {
    let table = match table {
        "assignments" | "attachments" | "discussion_topics" | "quizzes" | "wiki_pages" => table,
        _ => return Ok(()),
    };
    if ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_any(pool, ids).await?;
    let __res = {    sqlx::query(&format!(
        "UPDATE {table} SET could_be_locked = TRUE WHERE id = ANY($1)"
    ))
    .bind(scope.stored_slice(ids)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_tag_workflow_state(
    conn: &mut sqlx::PgConnection,
    tag_id: i64,
    state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE content_tags SET workflow_state = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(tag_id)
    .bind(state)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn soft_delete_content_tag(
    conn: &mut sqlx::PgConnection,
    tag_id: i64,
    now: NaiveDateTime,
) -> Result<ContentTagRow, sqlx::Error> {
    sqlx::query_as(
        "UPDATE content_tags \
         SET workflow_state = 'deleted', updated_at = CASE WHEN workflow_state = 'deleted' THEN updated_at ELSE $2 END \
         WHERE id = $1 \
         RETURNING id, content_id, content_type, context_id, context_type, title, tag, url, \
                   created_at, updated_at, comments, tag_type, context_module_id, position, indent, \
                   learning_outcome_id, context_code, workflow_state, associated_asset_id, \
                   associated_asset_type, new_tab, link_settings::text AS link_settings, \
                   root_account_id, external_data::text AS external_data",
    )
    .bind(tag_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn update_module_completion_requirements(
    conn: &mut sqlx::PgConnection,
    module_id: i64,
    reqs_yaml: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if let Some(yaml) = reqs_yaml {
        sqlx::query(
            "UPDATE context_modules SET completion_requirements = $2, updated_at = $3 WHERE id = $1",
        )
        .bind(module_id)
        .bind(yaml)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
    } else {
        sqlx::query("UPDATE context_modules SET updated_at = $2 WHERE id = $1")
            .bind(module_id)
            .bind(now)
            .execute(conn)
            .await
            .map(drop)
    }
}

/// `content.assignment` for a graded module item: the assignment itself, or
/// a live quiz's or topic's.
pub async fn item_assignment_id(pool: &PgPool, content_type: &str, content_id: i64) -> Result<Option<i64>, sqlx::Error> {
    let sql = match content_type {
        "Assignment" => return Ok(Some(content_id)),
        "DiscussionTopic" => "SELECT assignment_id FROM discussion_topics WHERE id = $1 AND workflow_state <> 'deleted'",
        "Quizzes::Quiz" => "SELECT assignment_id FROM quizzes WHERE id = $1 AND workflow_state <> 'deleted'",
        _ => return Ok(None),
    };
    Ok(sqlx::query_scalar::<_, Option<i64>>(sql).bind(content_id).fetch_optional(pool).await?.flatten())
}

/// Returns `(assignment_id, auditable, checkpoints_parent)` for a tag's assignment if any.
pub async fn tag_assignment_info_for_slm(
    pool: &PgPool,
    tag: &ContentTagRow,
) -> Result<Option<(i64, bool, bool)>, sqlx::Error> {
    let Some(cid) = tag.content_id else {
        return Ok(None);
    };
    let Some(aid) = item_assignment_id(pool, tag.content_type_str(), cid).await? else {
        return Ok(None);
    };
    let row: Option<(String, Option<String>, bool)> = sqlx::query_as(
        "SELECT workflow_state, grading_type, has_sub_assignments \
         FROM assignments WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(aid)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(ws, gt, subs)| {
        let auditable = ws == "published" && gt.as_deref() != Some("not_graded");
        (aid, auditable, subs)
    }))
}

pub async fn module_active_override_ids(
    conn: &mut sqlx::PgConnection,
    module_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignment_overrides \
         WHERE context_module_id = $1 AND workflow_state = 'active'",
    )
    .bind(module_id)
    .fetch_all(conn)
    .await
}

pub async fn delete_module_overrides(
    conn: &mut sqlx::PgConnection,
    module_id: i64,
    override_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "DELETE FROM assignment_override_students \
         WHERE context_module_id = $1 AND assignment_override_id = ANY($2)",
    )
    .bind(module_id)
    .bind(override_ids)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "UPDATE assignment_overrides \
         SET workflow_state = 'deleted', updated_at = $3 \
         WHERE context_module_id = $1 AND id = ANY($2) AND workflow_state = 'active'",
    )
    .bind(module_id)
    .bind(override_ids)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn course_section_name(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    section_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT name FROM course_sections \
         WHERE course_id = $1 AND id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(section_id)
    .fetch_optional(conn)
    .await
    .map(|o| o.flatten())
}

pub async fn non_collab_group_name(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    group_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT name FROM groups \
         WHERE context_type = 'Course' AND context_id = $1 AND id = $2 \
           AND workflow_state <> 'deleted' AND non_collaborative = TRUE",
    )
    .bind(course_id)
    .bind(group_id)
    .fetch_optional(conn)
    .await
    .map(|o| o.flatten())
}

pub async fn course_student_ids_in(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    candidate_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if candidate_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 AND user_id = ANY($2) \
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND workflow_state IN ('active', 'invited', 'creation_pending', 'completed')",
    )
    .bind(course_id)
    .bind(candidate_ids)
    .fetch_all(conn)
    .await
}

pub async fn find_active_module_override(
    conn: &mut sqlx::PgConnection,
    module_id: i64,
    override_id: i64,
) -> Result<Option<(i64, Option<String>, Option<i64>, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, set_type, set_id, title FROM assignment_overrides \
         WHERE context_module_id = $1 AND id = $2 AND workflow_state = 'active'",
    )
    .bind(module_id)
    .bind(override_id)
    .fetch_optional(conn)
    .await
}

pub async fn update_module_override_row(
    conn: &mut sqlx::PgConnection,
    override_id: i64,
    set_type: &str,
    set_id: Option<i64>,
    title: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE assignment_overrides \
         SET set_type = $2, set_id = $3, title = $4, updated_at = $5 \
         WHERE id = $1",
    )
    .bind(override_id)
    .bind(set_type)
    .bind(set_id)
    .bind(title)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn insert_module_override_row(
    conn: &mut sqlx::PgConnection,
    module_id: i64,
    root_account_id: i64,
    set_type: &str,
    set_id: Option<i64>,
    title: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO assignment_overrides \
            (context_module_id, root_account_id, set_type, set_id, title, workflow_state, \
             due_at_overridden, unlock_at_overridden, lock_at_overridden, unassign_item, \
             created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, 'active', FALSE, FALSE, FALSE, FALSE, $6, $6) \
         RETURNING id",
    )
    .bind(module_id)
    .bind(root_account_id)
    .bind(set_type)
    .bind(set_id)
    .bind(title)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn sync_module_override_students(
    conn: &mut sqlx::PgConnection,
    module_id: i64,
    override_id: i64,
    root_account_id: i64,
    student_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let existing: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM assignment_override_students \
         WHERE assignment_override_id = $1",
    )
    .bind(override_id)
    .fetch_all(&mut *conn)
    .await?;

    let want: HashSet<i64> = student_ids.iter().copied().collect();
    let to_del: Vec<i64> = existing.iter().copied().filter(|id| !want.contains(id)).collect();
    if !to_del.is_empty() {
        sqlx::query(
            "DELETE FROM assignment_override_students \
             WHERE assignment_override_id = $1 AND user_id = ANY($2)",
        )
        .bind(override_id)
        .bind(&to_del)
        .execute(&mut *conn)
        .await?;
    }

    let have: HashSet<i64> = existing.into_iter().collect();
    for &uid in student_ids {
        if !have.contains(&uid) {
            sqlx::query(
                "INSERT INTO assignment_override_students \
                    (assignment_override_id, context_module_id, user_id, workflow_state, \
                     root_account_id, created_at, updated_at) \
                 VALUES ($1, $2, $3, 'active', $4, $5, $5)",
            )
            .bind(override_id)
            .bind(module_id)
            .bind(uid)
            .bind(root_account_id)
            .bind(now)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

pub async fn clear_override_students(
    conn: &mut sqlx::PgConnection,
    override_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM assignment_override_students WHERE assignment_override_id = $1")
        .bind(override_id)
        .execute(conn)
        .await
        .map(drop)
}

// ============================================================================
// Progression evaluation queries & writes
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ProgSubmissionRow {
    pub id: i64,
    pub assignment_id: i64,
    pub workflow_state: String,
    pub score: Option<f64>,
    pub attempt: Option<i32>,
    pub excused: Option<bool>,
    pub posted_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ProgQuizSubmissionRow {
    pub id: i64,
    pub quiz_id: i64,
    pub workflow_state: String,
    pub kept_score: Option<f64>,
    pub attempt: Option<i32>,
}

pub async fn user_has_any_course_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM enrollments \
            WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' \
        )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn user_all_course_enrollments_completed(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let (total, completed): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COUNT(*) FILTER (WHERE es.state = 'completed') \
         FROM enrollments e \
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = $2 AND e.workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(total > 0 && total == completed)
}

pub async fn user_exists(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

pub async fn find_progression(
    pool: &PgPool,
    module_id: i64,
    user_id: i64,
) -> Result<Option<ProgressionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_module_id, user_id, requirements_met, workflow_state, \
                created_at, updated_at, collapsed, current_position, completed_at, \
                current, lock_version, evaluated_at, incomplete_requirements, root_account_id \
         FROM context_module_progressions \
         WHERE user_id = $1 AND context_module_id = $2 \
         LIMIT 1",
    )
    .bind(user_id)
    .bind(module_id)
    .fetch_optional(pool)
    .await
}

/// `create_and_ignore_on_duplicate`, which writes `NOW()` (the database's
/// clock, not the request's) into both timestamps.
pub(crate) fn returned_progression(
    scope: &crate::shards::WriteScope,
    mut r: ProgressionRow,
) -> Result<ProgressionRow, sqlx::Error> {
    r.id = scope.returned(r.id)?;
    r.context_module_id = scope.returned_opt(r.context_module_id)?;
    r.user_id = scope.returned_opt(r.user_id)?;
    r.root_account_id = scope.returned_opt(r.root_account_id)?;
    Ok(r)
}

pub async fn create_progression_if_missing(
    pool: &PgPool,
    module_id: i64,
    user_id: i64,
    root_account_id: i64,
) -> Result<ProgressionRow, sqlx::Error> {
    let inserted: Option<ProgressionRow> = { let mut scope = crate::shards::WriteScope::for_parent(pool, module_id).await?; let __raw: Option<ProgressionRow> = sqlx::query_as(
        "INSERT INTO context_module_progressions \
            (context_module_id, user_id, workflow_state, created_at, updated_at, \
             lock_version, root_account_id) \
         VALUES ($1, $2, 'locked', now() AT TIME ZONE 'UTC', now() AT TIME ZONE 'UTC', 0, $3) \
         ON CONFLICT (user_id, context_module_id) DO NOTHING \
         RETURNING id, context_module_id, user_id, requirements_met, workflow_state, \
                   created_at, updated_at, collapsed, current_position, completed_at, \
                   current, lock_version, evaluated_at, incomplete_requirements, root_account_id",
    )
    .bind(scope.stored(module_id)?)
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(root_account_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?; let __r = __raw.map(|r| returned_progression(&scope, r)).transpose()?; scope.tx.commit().await?; __r };

    // `create_and_ignore_on_duplicate` runs create callbacks only: no `after_save :touch_user`
    if let Some(row) = inserted {
        return Ok(row);
    }
    find_progression(pool, module_id, user_id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn save_evaluated_progression(
    pool: &PgPool,
    row: &ProgressionRow,
    now: NaiveDateTime,
) -> Result<ProgressionRow, sqlx::Error> {
    let updated: ProgressionRow = { let mut scope = crate::shards::WriteScope::for_parent(pool, row.id).await?; let __raw: ProgressionRow = sqlx::query_as(
        "UPDATE context_module_progressions \
         SET workflow_state = $2, \
             requirements_met = $3, \
             incomplete_requirements = $4, \
             current_position = $5, \
             completed_at = $6, \
             current = $7, \
             evaluated_at = $8, \
             lock_version = lock_version + 1, \
             updated_at = $9 \
         WHERE id = $1 \
         RETURNING id, context_module_id, user_id, requirements_met, workflow_state, \
                   created_at, updated_at, collapsed, current_position, completed_at, \
                   current, lock_version, evaluated_at, incomplete_requirements, root_account_id",
    )
    .bind(scope.stored(row.id)?)
    .bind(&row.workflow_state)
    .bind(&row.requirements_met)
    .bind(&row.incomplete_requirements)
    .bind(row.current_position)
    .bind(row.completed_at)
    .bind(row.current)
    .bind(row.evaluated_at)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = returned_progression(&scope, __raw)?; scope.tx.commit().await?; __r };

    if let Some(uid) = updated.user_id {
        touch_user(pool, uid, now).await?;
    }
    Ok(updated)
}

pub async fn mark_progressions_outdated(
    pool: &PgPool,
    prog_ids: &[i64],
    user_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_any(pool, prog_ids).await?;
    if !prog_ids.is_empty() {
        sqlx::query(
            // `update_all` bumps the optimistic `lock_version`
            "UPDATE context_module_progressions \
             SET current = false, lock_version = COALESCE(lock_version, 0) + 1 \
             WHERE id = ANY($1) AND current = true",
        )
        .bind(scope.stored_slice(prog_ids)?)
        .execute(&mut *scope.tx)
        .await?;
    }
    if !user_ids.is_empty() {
        sqlx::query("UPDATE users SET updated_at = $2 WHERE id = ANY($1)")
            .bind(scope.stored_slice(user_ids)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn active_submissions_for_progression(
    pool: &PgPool,
    user_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<ProgSubmissionRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_id, workflow_state, score, attempt, excused, posted_at \
         FROM submissions \
         WHERE user_id = $1 AND assignment_id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn quiz_submissions_for_progression(
    pool: &PgPool,
    user_id: i64,
    quiz_ids: &[i64],
) -> Result<Vec<ProgQuizSubmissionRow>, sqlx::Error> {
    if quiz_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, quiz_id, workflow_state, kept_score, attempt \
         FROM quiz_submissions \
         WHERE user_id = $1 AND quiz_id = ANY($2)",
    )
    .bind(user_id)
    .bind(quiz_ids)
    .fetch_all(pool)
    .await
}

pub async fn plugin_setting_enabled(pool: &PgPool, name: &str) -> Result<bool, sqlx::Error> {
    let disabled: Option<Option<bool>> = sqlx::query_scalar(
        "SELECT disabled FROM plugin_settings WHERE name = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await?;
    Ok(matches!(disabled, Some(Some(false)) | Some(None)))
}

// ============================================================================
// content_tag_assignment_data: checkpoints & assignment overrides
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct SubAssignmentMeta {
    pub id: i64,
    pub parent_assignment_id: i64,
    pub sub_assignment_tag: Option<String>,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
}

pub async fn sub_assignments_for_parents(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<SubAssignmentMeta>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, parent_assignment_id, sub_assignment_tag, points_possible, \
                due_at, unlock_at, lock_at, COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides \
         FROM assignments \
         WHERE parent_assignment_id = ANY($1) \
           AND workflow_state <> 'deleted' \
           AND sub_assignment_tag IN ('reply_to_topic', 'reply_to_entry') \
         ORDER BY id",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewSubMeta {
    pub id: i64,
    pub parent_assignment_id: i64,
    pub points_possible: Option<f64>,
    pub peer_review_count: Option<i32>,
    pub submission_types: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
}

pub async fn peer_review_sub_assignments_for_parents(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<PeerReviewSubMeta>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, parent_assignment_id, points_possible, peer_review_count, \
                submission_types, due_at, unlock_at, lock_at, \
                COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides \
         FROM assignments \
         WHERE parent_assignment_id = ANY($1) \
           AND \"type\" = 'PeerReviewSubAssignment' \
           AND workflow_state <> 'deleted' \
         ORDER BY id",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct OverrideDetailRow {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub quiz_id: Option<i64>,
    pub context_module_id: Option<i64>,
    pub set_type: String,
    pub set_id: Option<i64>,
    pub title: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub due_at_overridden: bool,
    pub unlock_at_overridden: bool,
    pub lock_at_overridden: bool,
    pub unassign_item: bool,
}

pub async fn active_overrides_for_tag_info(
    pool: &PgPool,
    assignment_ids: &[i64],
    quiz_ids: &[i64],
    module_ids: &[i64],
) -> Result<Vec<OverrideDetailRow>, sqlx::Error> {
    if assignment_ids.is_empty() && quiz_ids.is_empty() && module_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_id, quiz_id, context_module_id, set_type, set_id, \
                title, due_at, unlock_at, lock_at, \
                COALESCE(due_at_overridden, false) AS due_at_overridden, \
                COALESCE(unlock_at_overridden, false) AS unlock_at_overridden, \
                COALESCE(lock_at_overridden, false) AS lock_at_overridden, \
                COALESCE(unassign_item, false) AS unassign_item \
         FROM assignment_overrides \
         WHERE workflow_state = 'active' \
           AND (assignment_id = ANY($1) OR quiz_id = ANY($2) OR context_module_id = ANY($3)) \
         ORDER BY id",
    )
    .bind(assignment_ids)
    .bind(quiz_ids)
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

pub async fn active_override_students_map(
    pool: &PgPool,
    override_ids: &[i64],
) -> Result<HashMap<i64, Vec<i64>>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT assignment_override_id, user_id \
         FROM assignment_override_students \
         WHERE assignment_override_id = ANY($1) AND workflow_state = 'active' \
         ORDER BY id",
    )
    .bind(override_ids)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
    for (oid, uid) in rows {
        map.entry(oid).or_default().push(uid);
    }
    Ok(map)
}

pub async fn current_and_invited_course_user_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<HashSet<i64>, sqlx::Error> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 AND workflow_state IN ('active', 'invited', 'creation_pending')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseEnrollmentInfo {
    pub user_id: i64,
    pub course_section_id: i64,
    pub enrollment_type: String,
    pub workflow_state: String,
    pub associated_user_id: Option<i64>,
    pub limit_privileges_to_course_section: Option<bool>,
}

pub async fn course_enrollments_for_users(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<CourseEnrollmentInfo>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT user_id, course_section_id, type AS enrollment_type, workflow_state, \
                associated_user_id, limit_privileges_to_course_section \
         FROM enrollments \
         WHERE course_id = $1 AND user_id = ANY($2) AND workflow_state <> 'deleted' \
         ORDER BY id",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

pub async fn user_accepted_group_ids(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<HashMap<i64, HashSet<i64>>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT gm.user_id, gm.group_id \
         FROM group_memberships gm \
         JOIN groups g ON g.id = gm.group_id AND g.workflow_state <> 'deleted' \
         WHERE gm.user_id = ANY($1) AND gm.workflow_state = 'accepted'",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<i64, HashSet<i64>> = HashMap::new();
    for (uid, gid) in rows {
        map.entry(uid).or_default().insert(gid);
    }
    Ok(map)
}

pub async fn active_course_sections_count(
    pool: &PgPool,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM course_sections \
         WHERE course_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn user_time_zone(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT time_zone FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

pub async fn account_default_time_zone(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT default_time_zone FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

/// `context.context_modules.not_deleted` as `(id, name, position)`.
pub async fn not_deleted_module_names_positions(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, position FROM context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Saves the settings columns `ContextModule#update` writes.
#[allow(clippy::too_many_arguments)]
pub async fn update_context_module_settings(
    pool: &PgPool,
    module_id: i64,
    name: Option<&str>,
    unlock_at: Option<crate::civil_date::WideTime>,
    require_sequential_progress: Option<bool>,
    prerequisites: &str,
    completion_requirements: &str,
    completion_events: Option<&str>,
    requirement_count: Option<i32>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, module_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE context_modules
         SET name = $2, unlock_at = $3, require_sequential_progress = $4, prerequisites = $5,
             completion_requirements = $6, completion_events = $7, requirement_count = $8,
             updated_at = $9
         WHERE id = $1",
    )
    .bind(scope.stored(module_id)?)
    .bind(name)
    .bind(unlock_at)
    .bind(require_sequential_progress)
    .bind(prerequisites)
    .bind(completion_requirements)
    .bind(completion_events)
    .bind(requirement_count)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `context_module_progressions.where(current: true).update_all(current: false)`.
pub async fn invalidate_module_progressions(pool: &PgPool, module_id: i64) -> Result<u64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, module_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE context_module_progressions
         SET current = false, lock_version = COALESCE(lock_version, 0) + 1
         WHERE context_module_id = $1 AND current",
    )
    .bind(scope.stored(module_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(|r| r.rows_affected())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `context_module_progressions.where("current IS NULL OR current = false")`, by id.
pub async fn stale_module_progressions(
    pool: &PgPool,
    module_id: i64,
) -> Result<Vec<ProgressionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_module_id, user_id, requirements_met, workflow_state,
                created_at, updated_at, collapsed, current_position, completed_at,
                current, lock_version, evaluated_at, incomplete_requirements, root_account_id
         FROM context_module_progressions
         WHERE context_module_id = $1 AND (current IS NULL OR current = false)
         ORDER BY id",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await
}

/// `progression.update_column(:current, true)`.
pub async fn mark_progression_current(pool: &PgPool, progression_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, progression_id).await?;
    let __res = {
    sqlx::query("UPDATE context_module_progressions SET current = true WHERE id = $1")
        .bind(scope.stored(progression_id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `ContextModule#concluded_enrollment_user_ids` for one user: every enrollment
/// (joined to its state, deleted ones included) is `completed`.
pub async fn concluded_enrollment_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let hit: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM enrollments e
         INNER JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.user_id = $2
         GROUP BY e.user_id
         HAVING COUNT(CASE WHEN es.state <> 'completed' THEN 1 END) = 0",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(hit.is_some())
}

/// Content looked up by `ContextModule#add_item` for one item type.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AddItemAsset {
    pub id: i64,
    pub title: Option<String>,
    pub workflow_state: String,
    pub submission_types: Option<String>,
}

/// `context.<assoc>.<scope>.where(id:).first` as `ContextModule#add_item` does it.
/// `kind` is the underscored item type.
pub async fn add_item_asset(
    pool: &PgPool,
    course_id: i64,
    kind: &str,
    id: i64,
) -> Result<Option<AddItemAsset>, sqlx::Error> {
    let sql = match kind {
        "wiki_page" => {
            "SELECT id, title, workflow_state, NULL::text AS submission_types FROM wiki_pages \
             WHERE context_type = 'Course' AND context_id = $1 AND id = $2 ORDER BY id LIMIT 1"
        }
        "attachment" => {
            "SELECT id, display_name AS title, \
                    CASE WHEN locked THEN 'unpublished' ELSE 'active' END AS workflow_state, \
                    NULL::text AS submission_types FROM attachments \
             WHERE context_type = 'Course' AND context_id = $1 AND file_state <> 'deleted' \
               AND id = $2 ORDER BY id LIMIT 1"
        }
        "assignment" => {
            "SELECT id, title, workflow_state, submission_types FROM assignments \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' \
               AND id = $2 ORDER BY id LIMIT 1"
        }
        // `context.discussion_topics.active`
        "discussion_topic" => {
            "SELECT id, title, workflow_state, NULL::text AS submission_types FROM discussion_topics \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' \
               AND id = $2 ORDER BY id LIMIT 1"
        }
        "quiz" => {
            "SELECT id, title, workflow_state, NULL::text AS submission_types FROM quizzes \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' \
               AND id = $2 ORDER BY id LIMIT 1"
        }
        _ => return Ok(None),
    };
    sqlx::query_as(sql).bind(course_id).bind(id).fetch_optional(pool).await
}

/// `Assignment#submittable_object` for `submission_types` (`has_one :quiz`,
/// `:discussion_topic` (root topics by `created_at`), `:wiki_page`), as the
/// item kind it stands in as. Deleted rows count: the associations have no scope.
pub async fn submittable_asset(
    pool: &PgPool,
    assignment_id: i64,
    submission_types: Option<&str>,
) -> Result<Option<(&'static str, AddItemAsset)>, sqlx::Error> {
    let (kind, sql) = match submission_types {
        Some("online_quiz") => (
            "quiz",
            "SELECT id, title, workflow_state, NULL::text AS submission_types FROM quizzes \
             WHERE assignment_id = $1 LIMIT 1",
        ),
        Some("discussion_topic") => (
            "discussion_topic",
            "SELECT id, title, workflow_state, NULL::text AS submission_types FROM discussion_topics \
             WHERE assignment_id = $1 AND root_topic_id IS NULL ORDER BY created_at LIMIT 1",
        ),
        Some("wiki_page") => (
            "wiki_page",
            "SELECT id, title, workflow_state, NULL::text AS submission_types FROM wiki_pages \
             WHERE assignment_id = $1 LIMIT 1",
        ),
        _ => return Ok(None),
    };
    let row: Option<AddItemAsset> = sqlx::query_as(sql).bind(assignment_id).fetch_optional(pool).await?;
    Ok(row.map(|r| (kind, r)))
}

/// `content_tags.not_deleted.pluck(:position)` for one module.
pub async fn module_tag_positions(pool: &PgPool, module_id: i64) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT position FROM content_tags \
         WHERE context_module_id = $1 AND workflow_state <> 'deleted' AND position IS NOT NULL",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await
}

/// `ContextModule#batch_load_unpublished_topic_ids` after the module state change.
pub async fn unpublished_topic_ids(pool: &PgPool, topic_ids: &[i64]) -> Result<HashSet<i64>, sqlx::Error> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT t.content_id FROM content_tags t
         LEFT JOIN context_modules m ON t.context_module_id = m.id
         WHERE t.content_type = 'DiscussionTopic' AND t.content_id = ANY($1)
           AND (t.workflow_state = 'unpublished' OR
                (t.workflow_state <> 'deleted' AND m.workflow_state = 'unpublished'))",
    )
    .bind(topic_ids)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

/// `Lti::MessageHandler.for_context` after resolving the active tool proxies.
pub async fn module_message_handler(pool: &PgPool, id: i64, proxy_ids: &[i64]) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT mh.id FROM lti_message_handlers mh
         JOIN lti_resource_handlers rh ON rh.id = mh.resource_handler_id
         WHERE mh.id = $1 AND rh.tool_proxy_id = ANY($2)",
    )
    .bind(id)
    .bind(proxy_ids)
    .fetch_optional(pool)
    .await
}

/// New module item row, as `ContextModule#add_item` saves it.
pub struct NewModuleTag<'a> {
    pub course_id: i64,
    pub root_account_id: i64,
    pub module_id: i64,
    pub content_id: Option<i64>,
    pub content_type: Option<&'a str>,
    pub resource_link_id: Option<i64>,
    pub title: &'a str,
    pub url: Option<&'a str>,
    pub new_tab: Option<bool>,
    pub position: i32,
    pub indent: Option<i32>,
    pub workflow_state: &'a str,
}

pub async fn insert_module_tag(
    pool: &PgPool,
    t: &NewModuleTag<'_>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    insert_module_tag_conn(&mut conn, t, now).await
}

/// Raw `users.preferences` YAML.
pub async fn user_preferences_raw(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    let raw: Option<Option<String>> =
        sqlx::query_scalar("SELECT preferences FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(raw.flatten())
}

/// Reads a scalar (`sub_key IS NULL`) `user_preference_values` row's raw YAML value.
pub async fn get_user_preference_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
) -> Result<Option<String>, sqlx::Error> {
    let raw: Option<Option<String>> = sqlx::query_scalar(
        "SELECT value FROM user_preference_values \
         WHERE user_id = $1 AND key = $2 AND sub_key IS NULL LIMIT 1",
    )
    .bind(user_id)
    .bind(key)
    .fetch_optional(pool)
    .await?;
    Ok(raw.flatten())
}

/// Upserts a scalar (`sub_key IS NULL`) `user_preference_values` row.
pub async fn upsert_user_preference_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    yaml_value: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO user_preference_values (user_id, key, sub_key, value) \
         VALUES ($1, $2, NULL, $3) \
         ON CONFLICT (user_id, key) WHERE sub_key IS NULL \
         DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(scope.stored(user_id)?)
    .bind(key)
    .bind(yaml_value)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Writes `users.preferences` YAML and bumps `updated_at`.
pub async fn update_user_preferences_yaml(
    pool: &PgPool,
    user_id: i64,
    preferences_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("UPDATE users SET preferences = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(preferences_yaml)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Updates editable columns on a module `content_tags` row and returns the updated row.
pub async fn update_content_tag_fields(
    pool: &PgPool,
    tag_id: i64,
    title: Option<&str>,
    url: Option<&str>,
    indent: Option<i32>,
    new_tab: Option<bool>,
    now: NaiveDateTime,
) -> Result<ContentTagRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, tag_id).await?;
    let mut __res: ContentTagRow = {
    sqlx::query_as(
        "UPDATE content_tags \
         SET title = $2, url = $3, indent = $4, new_tab = $5, updated_at = $6 \
         WHERE id = $1 \
         RETURNING id, content_id, content_type, context_id, context_type, title, tag, url, \
                   created_at, updated_at, comments, tag_type, context_module_id, position, indent, \
                   learning_outcome_id, context_code, workflow_state, associated_asset_id, \
                   associated_asset_type, new_tab, link_settings::text AS link_settings, \
                   root_account_id, external_data::text AS external_data",
    )
    .bind(scope.stored(tag_id)?)
    .bind(title)
    .bind(url)
    .bind(indent)
    .bind(new_tab)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.content_id = scope.returned_opt(__res.content_id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.context_module_id = scope.returned_opt(__res.context_module_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

fn estimated_duration_col(col: &str) -> Option<&'static str> {
    match col {
        "assignment_id" => Some("assignment_id"),
        "attachment_id" => Some("attachment_id"),
        "wiki_page_id" => Some("wiki_page_id"),
        "quiz_id" => Some("quiz_id"),
        "discussion_topic_id" => Some("discussion_topic_id"),
        "content_tag_id" => Some("content_tag_id"),
        _ => None,
    }
}

pub async fn find_estimated_duration_id(
    pool: &PgPool,
    col: &str,
    ref_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let Some(col) = estimated_duration_col(col) else {
        return Ok(None);
    };
    sqlx::query_scalar(&format!(
        "SELECT id FROM estimated_durations WHERE {col} = $1 LIMIT 1"
    ))
    .bind(ref_id)
    .fetch_optional(pool)
    .await
}

pub async fn delete_estimated_duration(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("DELETE FROM estimated_durations WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_estimated_duration(
    pool: &PgPool,
    id: i64,
    duration_iso: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE estimated_durations SET duration = $2::interval, updated_at = $3 WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(duration_iso)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn insert_estimated_duration(
    pool: &PgPool,
    col: &str,
    ref_id: i64,
    root_account_id: i64,
    duration_iso: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let Some(col) = estimated_duration_col(col) else {
        return Ok(());
    };

    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let __res = {    sqlx::query(&format!(
        "INSERT INTO estimated_durations ({col}, duration, root_account_id, created_at, updated_at) \
         VALUES ($1, $2::interval, $3, $4, $4)"
    ))
    .bind(scope.stored(ref_id)?)
    .bind(duration_iso)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[derive(Clone, Debug, FromRow)]
pub struct AssetForRename {
    pub id: i64,
    pub title: Option<String>,
    pub assignment_id: Option<i64>,
    pub submission_types: Option<String>,
    pub has_sub_assignments: bool,
    pub group_category_id: Option<i64>,
    pub root_topic_id: Option<i64>,
    pub is_announcement: bool,
    pub wiki_id: Option<i64>,
    pub quiz_type: Option<String>,
    pub could_be_locked: Option<bool>,
}

/// Loads the asset backing a module item when it belongs to `course_id` (`asset_context_matches?`).
pub async fn load_asset_for_rename(
    pool: &PgPool,
    course_id: i64,
    content_type: &str,
    content_id: i64,
) -> Result<Option<AssetForRename>, sqlx::Error> {
    let sql = match content_type {
        "Assignment" => {
            "SELECT id, title, could_be_locked, NULL::bigint AS assignment_id, submission_types, \
                    COALESCE(has_sub_assignments, FALSE) AS has_sub_assignments, \
                    NULL::bigint AS group_category_id, NULL::bigint AS root_topic_id, \
                    FALSE AS is_announcement, NULL::bigint AS wiki_id, NULL::text AS quiz_type \
             FROM assignments \
             WHERE context_type = 'Course' AND context_id = $1 AND id = $2 LIMIT 1"
        }
        "Quizzes::Quiz" => {
            "SELECT id, title, could_be_locked, assignment_id, NULL::text AS submission_types, \
                    FALSE AS has_sub_assignments, NULL::bigint AS group_category_id, \
                    NULL::bigint AS root_topic_id, FALSE AS is_announcement, \
                    NULL::bigint AS wiki_id, quiz_type \
             FROM quizzes \
             WHERE context_type = 'Course' AND context_id = $1 AND id = $2 LIMIT 1"
        }
        "DiscussionTopic" => {
            "SELECT id, title, could_be_locked, assignment_id, NULL::text AS submission_types, \
                    FALSE AS has_sub_assignments, group_category_id, root_topic_id, \
                    COALESCE(type = 'Announcement', FALSE) AS is_announcement, NULL::bigint AS wiki_id, \
                    NULL::text AS quiz_type \
             FROM discussion_topics \
             WHERE context_type = 'Course' AND context_id = $1 AND id = $2 LIMIT 1"
        }
        "WikiPage" => {
            "SELECT id, title, could_be_locked, assignment_id, NULL::text AS submission_types, \
                    FALSE AS has_sub_assignments, NULL::bigint AS group_category_id, \
                    NULL::bigint AS root_topic_id, FALSE AS is_announcement, \
                    wiki_id, NULL::text AS quiz_type \
             FROM wiki_pages \
             WHERE context_type = 'Course' AND context_id = $1 AND id = $2 LIMIT 1"
        }
        _ => return Ok(None),
    };
    sqlx::query_as(sql)
        .bind(course_id)
        .bind(content_id)
        .fetch_optional(pool)
        .await
}

pub async fn update_assignment_title(
    pool: &PgPool,
    id: i64,
    title: &str,
    loaded_lock: Option<Option<bool>>,
    now: NaiveDateTime,
) -> Result<(), crate::assignment_versions::VersionError> {
    use crate::assignment_versions as av;
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let row: Option<Option<i64>> = sqlx::query_scalar(
        "UPDATE assignments SET title = $2, updated_at = $3
         WHERE id = $1 AND title IS DISTINCT FROM $2 RETURNING assignment_group_id",
    )
    .bind(scope.stored(id)?)
    .bind(title)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await?;
    if let Some(group) = row {
        let mut attrs = av::load_row_attrs(&mut scope.tx, "assignments", id).await?;
        // ContentTag saves with update_all after it loaded the assignment.
        // Its in-memory copy still has the previous value when versioned.
        if let Some(value) = loaded_lock {
            use canvas_core::yaml::Value;
            attrs.set("could_be_locked", value.map_or(Value::Nil, Value::Bool));
        }
        av::insert_version(&mut scope.tx, id, &attrs.version_yaml(&["title"]), now).await?;
        if let Some(group) = group {
            sqlx::query("UPDATE assignment_groups SET updated_at = $2 WHERE id = $1")
                .bind(group)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
        }
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn update_quiz_title(
    pool: &PgPool,
    id: i64,
    title: &str,
    from_assignment: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let before = crate::quiz_versions::snapshot(pool, id).await?;
    { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __r = sqlx::query("UPDATE quizzes SET title = $2, updated_at = $3, last_assignment_id = COALESCE(assignment_id, last_assignment_id) WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(title)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    let leading: &[&str] = if from_assignment {
        &[
            "assignment_id",
            "title",
            "description",
            "due_at",
            "unlock_at",
            "lock_at",
            "points_possible",
            "assignment_group_id",
            "workflow_state",
        ]
    } else {
        &[]
    };
    crate::quiz_versions::after_save_leading(pool, Some(&before), id, now, leading).await?;
    Ok(())
}

pub async fn update_discussion_topic_title(
    pool: &PgPool,
    id: i64,
    title: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE discussion_topics SET title = $2, edited_at = $3, updated_at = $3 WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(title)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `ContentTag.update_for(asset)` title sync: updates all non-deleted tags pointing to
/// `(content_type, content_id)` (excluding learning outcome links) and returns their
/// `context_module_id`s so the caller can touch those modules.
pub async fn sync_content_tags_title(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
    title: &str,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, content_id).await?;
    let ids: Vec<Option<i64>> = sqlx::query_scalar(
        "UPDATE content_tags \
         SET title = $3, updated_at = $4, \
             workflow_state = CASE WHEN content_type = 'Assignment' THEN COALESCE( \
                 (SELECT CASE a.workflow_state WHEN 'published' THEN 'active' WHEN 'unpublished' THEN 'unpublished' END \
                    FROM assignments a WHERE a.id = $2), workflow_state) ELSE workflow_state END \
         WHERE content_type = $1 AND content_id = $2 \
           AND workflow_state <> 'deleted' \
           AND COALESCE(tag_type, '') <> 'learning_outcome_association' \
         RETURNING context_module_id",
    )
    .bind(content_type)
    .bind(scope.stored(content_id)?)
    .bind(title)
    .bind(now)
    .fetch_all(&mut *scope.tx)
    .await?;
    let __res = uniq_i64(ids.into_iter().flatten());
    let __res = scope.returned_slice(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn wiki_front_page_url(
    pool: &PgPool,
    wiki_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let raw: Option<Option<String>> =
        sqlx::query_scalar("SELECT front_page_url FROM wikis WHERE id = $1")
            .bind(wiki_id)
            .fetch_optional(pool)
            .await?;
    Ok(raw.flatten())
}

// --- API module & item write helpers ---

pub async fn find_wiki_page_for_add_by_url(
    pool: &PgPool,
    course_id: i64,
    url: &str,
) -> Result<Option<AddItemAsset>, sqlx::Error> {
    sqlx::query_as(
        "SELECT wp.id, wp.title, wp.workflow_state, NULL::text AS submission_types \
         FROM wiki_pages wp \
         JOIN courses c ON c.wiki_id = wp.wiki_id \
         WHERE c.id = $1 AND wp.url = $2 AND wp.workflow_state <> 'deleted' \
         ORDER BY wp.id LIMIT 1",
    )
    .bind(course_id)
    .bind(url)
    .fetch_optional(pool)
    .await
}

pub async fn resolve_tag_position_conflicts(
    conn: &mut PgConnection,
    module_id: i64,
    requested_position: i32,
) -> Result<(), sqlx::Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM content_tags \
         WHERE context_module_id = $1 AND workflow_state <> 'deleted' AND position = $2)",
    )
    .bind(module_id)
    .bind(requested_position)
    .fetch_one(&mut *conn)
    .await?;
    if exists {
        sqlx::query(
            "UPDATE content_tags SET position = position + 1 \
             WHERE context_module_id = $1 AND workflow_state <> 'deleted' AND position >= $2",
        )
        .bind(module_id)
        .bind(requested_position)
        .execute(conn)
        .await?;
    }
    Ok(())
}

pub async fn max_tag_position_conn(
    conn: &mut PgConnection,
    module_id: i64,
) -> Result<i32, sqlx::Error> {
    let max: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM content_tags \
         WHERE context_module_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(module_id)
    .fetch_one(conn)
    .await?;
    Ok(max.unwrap_or(0))
}

pub async fn insert_module_tag_conn(
    conn: &mut PgConnection,
    t: &NewModuleTag<'_>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO content_tags \
           (content_id, content_type, context_id, context_type, title, url, created_at, updated_at, \
            comments, tag_type, context_module_id, position, indent, context_code, workflow_state, \
            new_tab, root_account_id, associated_asset_id, associated_asset_type) \
         VALUES ($1, $2, $3, 'Course', $4, $5, $6, $6, '', 'context_module', $7, $8, $9, \
                 'course_' || $3::text, $10, $11, $12, $13, CASE WHEN $13::bigint IS NULL THEN NULL ELSE 'Lti::ResourceLink' END) RETURNING id",
    )
    .bind(t.content_id)
    .bind(t.content_type)
    .bind(t.course_id)
    .bind(t.title)
    .bind(t.url)
    .bind(now)
    .bind(t.module_id)
    .bind(t.position)
    .bind(t.indent)
    .bind(t.workflow_state)
    .bind(t.new_tab)
    .bind(t.root_account_id)
    .bind(t.resource_link_id)
    .fetch_one(conn)
    .await
}

pub async fn mark_could_be_locked_conn(
    conn: &mut PgConnection,
    table: &str,
    ids: &[i64],
) -> Result<(), sqlx::Error> {
    let table = match table {
        "assignments" | "attachments" | "discussion_topics" | "quizzes" | "wiki_pages" => table,
        _ => return Ok(()),
    };
    if ids.is_empty() {
        return Ok(());
    }
    sqlx::query(&format!(
        "UPDATE {table} SET could_be_locked = TRUE WHERE id = ANY($1)"
    ))
    .bind(ids)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn touch_context_modules_conn(
    conn: &mut PgConnection,
    ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if ids.is_empty() {
        return Ok(());
    }
    sqlx::query("UPDATE context_modules SET updated_at = $2 WHERE id = ANY($1)")
        .bind(ids)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn tag_insert_at(
    conn: &mut PgConnection,
    module_id: i64,
    tag_id: i64,
    cur_pos: Option<i32>,
    target_pos: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if cur_pos == Some(target_pos) {
        return Ok(());
    }
    match cur_pos {
        Some(cp) if target_pos < cp => {
            sqlx::query(
                "UPDATE content_tags SET position = position + 1 \
                 WHERE context_module_id = $1 AND workflow_state <> 'deleted' \
                   AND position >= $2 AND position <= $3",
            )
            .bind(module_id)
            .bind(target_pos)
            .bind(cp - 1)
            .execute(&mut *conn)
            .await?;
        }
        Some(cp) => {
            sqlx::query(
                "UPDATE content_tags SET position = position - 1 \
                 WHERE context_module_id = $1 AND workflow_state <> 'deleted' \
                   AND position >= $2 AND position <= $3",
            )
            .bind(module_id)
            .bind(cp + 1)
            .bind(target_pos)
            .execute(&mut *conn)
            .await?;
        }
        None => {
            sqlx::query(
                "UPDATE content_tags SET position = position + 1 \
                 WHERE context_module_id = $1 AND workflow_state <> 'deleted' \
                   AND position >= $2",
            )
            .bind(module_id)
            .bind(target_pos)
            .execute(&mut *conn)
            .await?;
        }
    }
    sqlx::query("UPDATE content_tags SET position = $2, updated_at = $3 WHERE id = $1")
        .bind(tag_id)
        .bind(target_pos)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn tag_remove_from_list(
    conn: &mut PgConnection,
    module_id: i64,
    tag_id: i64,
    cur_pos: Option<i32>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let Some(cp) = cur_pos else {
        return Ok(());
    };
    sqlx::query(
        "UPDATE content_tags SET position = position - 1 \
         WHERE context_module_id = $1 AND workflow_state <> 'deleted' AND position > $2",
    )
    .bind(module_id)
    .bind(cp)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE content_tags SET position = NULL, updated_at = $2 WHERE id = $1")
        .bind(tag_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn context_modules_by_ids_conn(
    conn: &mut PgConnection,
    ids: &[i64],
) -> Result<Vec<ContextModuleRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_id, context_type, name, position, prerequisites,
                completion_requirements, created_at, updated_at, workflow_state, deleted_at,
                unlock_at, require_sequential_progress, completion_events, requirement_count,
                root_account_id
         FROM context_modules WHERE id = ANY($1)
         ORDER BY position, id",
    )
    .bind(ids)
    .fetch_all(conn)
    .await
}

pub async fn module_non_deleted_tags_conn(
    conn: &mut PgConnection,
    module_id: i64,
) -> Result<Vec<ContentTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content_id, content_type, context_id, context_type, title, tag, url, \
                created_at, updated_at, comments, tag_type, context_module_id, position, indent, \
                learning_outcome_id, context_code, workflow_state, associated_asset_id, \
                associated_asset_type, new_tab, link_settings::text AS link_settings, \
                root_account_id, external_data::text AS external_data \
         FROM content_tags \
         WHERE context_module_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY position ASC, id ASC",
    )
    .bind(module_id)
    .fetch_all(conn)
    .await
}

pub async fn graded_discussion_ids_conn(
    conn: &mut PgConnection,
    ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM discussion_topics \
         WHERE id = ANY($1) AND assignment_id IS NOT NULL",
    )
    .bind(ids)
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().collect())
}

#[allow(clippy::too_many_arguments)]
pub async fn update_content_tag_full(
    conn: &mut PgConnection,
    tag_id: i64,
    title: Option<&str>,
    url: Option<&str>,
    indent: Option<i32>,
    new_tab: Option<bool>,
    context_module_id: i64,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE content_tags \
         SET title = $2, url = $3, indent = $4, new_tab = $5, context_module_id = $6, \
             workflow_state = $7, updated_at = $8 \
         WHERE id = $1",
    )
    .bind(tag_id)
    .bind(title)
    .bind(url)
    .bind(indent)
    .bind(new_tab)
    .bind(context_module_id)
    .bind(workflow_state)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// `Submittable#sync_assignment` after saving a conditional release page.
pub async fn sync_wiki_assignment(
    conn: &mut PgConnection,
    course_id: i64,
    assignment_id: i64,
    title: Option<&str>,
    published: bool,
    publishing: bool,
    now: NaiveDateTime,
) -> Result<bool, crate::assignment_versions::VersionError> {
    use crate::assignment_versions as av;
    use sqlx::Connection;

    let mut tx = conn.begin().await?;
    let state_changed: Option<bool> = sqlx::query_scalar(
        "WITH old AS (SELECT id, workflow_state FROM assignments
          WHERE id = $1 AND context_type = 'Course' AND context_id = $2 FOR UPDATE)
         UPDATE assignments a SET title = $3, workflow_state = $4, submission_types = 'wiki_page', updated_at = $5
         FROM old WHERE a.id = old.id
           AND (a.title, a.workflow_state, a.submission_types) IS DISTINCT FROM ($3, $4, 'wiki_page')
         RETURNING old.workflow_state IS DISTINCT FROM $4",
    )
    .bind(assignment_id)
    .bind(course_id)
    .bind(title)
    .bind(if published { "published" } else { "unpublished" })
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?;
    if state_changed.is_some() {
        let attrs = av::load_row_attrs(&mut tx, "assignments", assignment_id).await?;
        let mut leading = vec![
            "title",
            "submission_types",
            "workflow_state",
            "points_possible",
            "final_grader_id",
            "grader_count",
            "grader_names_visible_to_final_grader",
            "grader_comments_visible_to_graders",
            "graders_anonymous_to_graders",
            "grading_type",
        ];
        if !publishing {
            leading.extend([
                "group_category_id",
                "turnitin_enabled",
                "vericite_enabled",
                "anonymous_grading",
                "moderated_grading",
                "lti_context_id",
                "peer_review_count",
                "peer_reviews",
                "context_type",
            ]);
        }
        let yaml = attrs.version_yaml(&leading);
        av::insert_version(&mut tx, assignment_id, &yaml, now).await?;
    }
    tx.commit().await?;
    Ok(state_changed.unwrap_or(false))
}

/// Publish the assignment and its checkpoints, keeping each save and
/// its simply_versioned snapshot on the caller's transaction.
pub async fn update_assignment_workflow_state_conn(
    conn: &mut PgConnection,
    course_id: i64,
    assignment_id: i64,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<bool, crate::assignment_versions::VersionError> {
    use crate::assignment_versions as av;
    use sqlx::Connection;
    let mut tx = conn.begin().await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE assignments SET workflow_state = $2, updated_at = $3
          WHERE (id = $1 OR parent_assignment_id = $1) AND workflow_state <> $2
            AND context_type = 'Course' AND context_id = $4 AND workflow_state <> 'deleted'
          RETURNING id",
    )
    .bind(assignment_id)
    .bind(workflow_state)
    .bind(now)
    .bind(course_id)
    .fetch_all(&mut *tx)
    .await?;
    for &id in &ids {
        let attrs = av::load_row_attrs(&mut tx, "assignments", id).await?;
        let yaml = attrs.version_yaml(&["workflow_state", "context_type", "title", "points_possible"]);
        av::insert_version(&mut tx, id, &yaml, now).await?;
    }
    if !ids.is_empty() {
        sqlx::query(
            "UPDATE assignment_groups SET updated_at = $2 WHERE id IN
                     (SELECT assignment_group_id FROM assignments WHERE id = ANY($1))",
        )
        .bind(&ids)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(!ids.is_empty())
}

/// Attachment#publish! or the bulk trigger's explicit lock. Saving a
/// text attachment without an encoding also schedules infer_encoding.
pub async fn publish_attachment(
    conn: &mut PgConnection,
    id: i64,
    course_id: i64,
    publish: bool,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let infer: Option<bool> = sqlx::query_scalar(
        "UPDATE attachments SET locked = $2, updated_at = $3
          WHERE id = $1 AND context_type = 'Course' AND context_id = $4
          RETURNING encoding IS NULL AND COALESCE(content_type LIKE '%text%', false)",
    )
    .bind(id)
    .bind(!publish)
    .bind(now)
    .bind(course_id)
    .fetch_optional(conn)
    .await?;
    Ok(infer.unwrap_or(false))
}

pub async fn publish_topic(
    conn: &mut PgConnection,
    id: i64,
    course_id: i64,
    publish: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE discussion_topics
            SET workflow_state = CASE WHEN NOT $2 THEN 'unpublished'
                                      WHEN delayed_post_at > $3 THEN 'post_delayed' ELSE 'active' END,
                last_reply_at = CASE WHEN $2 THEN $3 ELSE last_reply_at END,
                posted_at = CASE WHEN $2 THEN $3 ELSE posted_at END, updated_at = $3
          WHERE id = $1 AND context_type = 'Course' AND context_id = $4",
    )
    .bind(id)
    .bind(publish)
    .bind(now)
    .bind(course_id)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn publish_classic_quiz(
    conn: &mut PgConnection,
    id: i64,
    course_id: i64,
    data: Option<(String, Option<f64>, i32)>,
    now: NaiveDateTime,
) -> Result<(), crate::assignment_versions::VersionError> {
    use crate::assignment_versions as av;
    use sqlx::Connection;
    let mut tx = conn.begin().await?;
    if let Some((yaml, points, count)) = data {
        sqlx::query(
            "UPDATE quizzes SET workflow_state = 'available', published_at = $2,
                    updated_at = $2, quiz_data = $3, points_possible = $4, question_count = $5,
                    unpublished_question_count = $5, last_assignment_id = COALESCE(assignment_id, last_assignment_id)
              WHERE id = $1 AND context_type = 'Course' AND context_id = $6",
        )
        .bind(id)
        .bind(now)
        .bind(yaml)
        .bind(points)
        .bind(count)
        .bind(course_id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE quizzes SET workflow_state = 'unpublished', updated_at = $2,
                    last_assignment_id = COALESCE(assignment_id, last_assignment_id)
              WHERE id = $1 AND context_type = 'Course' AND context_id = $3",
        )
        .bind(id)
        .bind(now)
        .bind(course_id)
        .execute(&mut *tx)
        .await?;
    }
    let attrs = av::load_row_attrs(&mut tx, "quizzes", id).await?;
    let yaml = attrs.version_yaml(&["workflow_state"]);
    av::insert_typed_version(&mut tx, "Quizzes::Quiz", id, &yaml, i32::MAX, now).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn sync_content_tags_workflow_state_conn(
    conn: &mut PgConnection,
    content_type: &str,
    content_id: i64,
    exclude_tag_id: i64,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let ids: Vec<Option<i64>> = sqlx::query_scalar(
        "UPDATE content_tags SET workflow_state = $4, updated_at = $5 \
         WHERE content_type = $1 AND content_id = $2 AND id <> $3 \
           AND workflow_state <> 'deleted' AND workflow_state <> $4 \
         RETURNING context_module_id",
    )
    .bind(content_type)
    .bind(content_id)
    .bind(exclude_tag_id)
    .bind(workflow_state)
    .bind(now)
    .fetch_all(conn)
    .await?;
    Ok(uniq_i64(ids.into_iter().flatten()))
}

pub async fn module_insert_at(
    conn: &mut PgConnection,
    course_id: i64,
    module_id: i64,
    cur_pos: Option<i32>,
    target_pos: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if cur_pos == Some(target_pos) {
        return Ok(());
    }
    match cur_pos {
        Some(cp) if target_pos < cp => {
            sqlx::query(
                "UPDATE context_modules SET position = position + 1 \
                 WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' \
                   AND position >= $2 AND position <= $3",
            )
            .bind(course_id)
            .bind(target_pos)
            .bind(cp - 1)
            .execute(&mut *conn)
            .await?;
        }
        Some(cp) => {
            sqlx::query(
                "UPDATE context_modules SET position = position - 1 \
                 WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' \
                   AND position >= $2 AND position <= $3",
            )
            .bind(course_id)
            .bind(cp + 1)
            .bind(target_pos)
            .execute(&mut *conn)
            .await?;
        }
        None => {
            sqlx::query(
                "UPDATE context_modules SET position = position + 1 \
                 WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' \
                   AND position >= $2",
            )
            .bind(course_id)
            .bind(target_pos)
            .execute(&mut *conn)
            .await?;
        }
    }
    sqlx::query("UPDATE context_modules SET position = $2, updated_at = $3 WHERE id = $1")
        .bind(module_id)
        .bind(target_pos)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn course_modules_not_deleted_conn(
    conn: &mut PgConnection,
    course_id: i64,
) -> Result<Vec<ContextModuleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, name, position, prerequisites,
                completion_requirements, created_at, updated_at, workflow_state, deleted_at,
                unlock_at, require_sequential_progress, completion_events, requirement_count,
                root_account_id
         FROM context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY position, id",
    )
    .bind(course_id)
    .fetch_all(conn)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_context_module_settings_conn(
    conn: &mut PgConnection,
    module_id: i64,
    name: Option<&str>,
    unlock_at: Option<crate::civil_date::WideTime>,
    require_sequential_progress: Option<bool>,
    prerequisites: &str,
    completion_requirements: Option<&str>,
    completion_events: Option<&str>,
    requirement_count: Option<i32>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE context_modules \
         SET name = $2, unlock_at = $3, require_sequential_progress = $4, \
             prerequisites = $5, completion_requirements = $6, completion_events = $7, \
             requirement_count = $8, updated_at = $9 \
         WHERE id = $1",
    )
    .bind(module_id)
    .bind(name)
    .bind(unlock_at)
    .bind(require_sequential_progress)
    .bind(prerequisites)
    .bind(completion_requirements)
    .bind(completion_events)
    .bind(requirement_count)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

// ============================================================================
// Wave 11: Sync SLM for module_assignment_overrides#bulk_update
// ============================================================================

/// Returns true if any assignment or course setting requires Rails' full SLM
/// (anonymous/moderated audit events, checkpoint sub-assignments, or active late policy).
pub async fn module_slm_blockers(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    slm_blockers_inner(pool, course_id, assignment_ids, true).await
}

/// Like [`module_slm_blockers`], allowing checkpointed parents (handled by
/// [`recompute_slm_with_checkpoints`]).
pub async fn slm_blockers_with_checkpoints(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    slm_blockers_inner(pool, course_id, assignment_ids, false).await
}

async fn slm_blockers_inner(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    block_checkpoints: bool,
) -> Result<bool, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(false);
    }
    let asg_blocker: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM assignments
            WHERE id = ANY($1)
              AND workflow_state <> 'deleted'
              AND (COALESCE(anonymous_grading, FALSE) = TRUE
                   OR COALESCE(moderated_grading, FALSE) = TRUE
                   OR ($2 AND COALESCE(has_sub_assignments, FALSE) = TRUE))
         )",
    )
    .bind(assignment_ids)
    .bind(block_checkpoints)
    .fetch_one(pool)
    .await?;
    if asg_blocker {
        return Ok(true);
    }
    let lp_blocker: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM late_policies
            WHERE course_id = $1
              AND (COALESCE(late_submission_deduction_enabled, FALSE) = TRUE
                   OR COALESCE(missing_submission_deduction_enabled, FALSE) = TRUE)
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(lp_blocker)
}

#[derive(FromRow)]
struct SlmEnrollmentCount {
    user_id: i64,
    accepted_count: i64,
    prior_count: i64,
}

#[derive(FromRow)]
pub struct SlmEffectiveDueDate {
    pub assignment_id: i64,
    pub student_id: i64,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub grading_period_id: Option<i64>,
}

/// `EffectiveDueDates` (`lib/effective_due_dates.rb`) for the given students:
/// one row per (assignment, student) the assignment is visible to, with the
/// due date that applies and its grading period.
pub async fn effective_due_date_rows(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    student_ids: &[i64],
    deprioritize_nonactive: bool,
) -> Result<Vec<SlmEffectiveDueDate>, sqlx::Error> {
    let active_in_section_sql = if deprioritize_nonactive {
        "e.workflow_state = 'active'"
    } else {
        "TRUE"
    };
    let sql = format!(
        "WITH models AS (
            SELECT * FROM assignments
            WHERE id = ANY($1)
              AND workflow_state <> 'deleted'
              AND context_id = $2 AND context_type = 'Course'
        ),
        direct_assignment_overrides AS (
            SELECT o.id, o.assignment_id, o.set_type, o.set_id, o.due_at_overridden,
                   CASE WHEN o.due_at_overridden IS TRUE THEN o.due_at ELSE a.due_at END AS due_at,
                   o.unassign_item
            FROM models a
            INNER JOIN assignment_overrides o ON o.assignment_id = a.id
            WHERE o.workflow_state = 'active'
        ),
        tags AS (
            SELECT t.id, t.context_module_id, t.content_id,
                   qt.context_module_id AS quiz_context_module_id,
                   q.assignment_id AS quiz_assignment_id,
                   dt.context_module_id AS discussion_context_module_id,
                   d.assignment_id AS discussion_assignment_id,
                   wt.context_module_id AS wiki_context_module_id,
                   w.assignment_id AS wiki_assignment_id
            FROM models a
            LEFT JOIN content_tags t ON t.content_id = a.id AND t.content_type = 'Assignment'
            LEFT JOIN quizzes q ON q.assignment_id = a.id
            LEFT JOIN content_tags qt ON qt.content_id = q.id AND qt.content_type = 'Quizzes::Quiz'
            LEFT JOIN discussion_topics d ON d.assignment_id = a.id
            LEFT JOIN content_tags dt ON dt.content_id = d.id AND dt.content_type = 'DiscussionTopic'
            LEFT JOIN wiki_pages w ON w.assignment_id = a.id
            LEFT JOIN content_tags wt ON wt.content_id = w.id AND wt.content_type = 'WikiPage'
            WHERE COALESCE(t.tag_type, qt.tag_type, dt.tag_type, wt.tag_type) = 'context_module'
              AND COALESCE(t.workflow_state, qt.workflow_state, dt.workflow_state, wt.workflow_state) <> 'deleted'
        ),
        modules AS (
            SELECT a.id AS item_assignment_id, m.id
            FROM models a, tags t
            INNER JOIN context_modules m ON m.id = COALESCE(t.context_module_id, t.quiz_context_module_id, t.discussion_context_module_id, t.wiki_context_module_id)
            WHERE m.workflow_state <> 'deleted'
              AND a.id = COALESCE(t.content_id, t.quiz_assignment_id, t.discussion_assignment_id, t.wiki_assignment_id)
        ),
        module_overrides AS (
            SELECT o.id, a.id AS assignment_id, o.set_type, o.set_id, FALSE AS due_at_overridden,
                   a.due_at, o.unassign_item
            FROM models a, tags t, modules m
            INNER JOIN assignment_overrides o ON o.context_module_id = m.id
            WHERE o.workflow_state = 'active'
              AND m.id = COALESCE(t.context_module_id, t.quiz_context_module_id, t.discussion_context_module_id, t.wiki_context_module_id)
              AND a.id = COALESCE(t.content_id, t.quiz_assignment_id, t.discussion_assignment_id, t.wiki_assignment_id)
        ),
        overrides AS (
            SELECT * FROM direct_assignment_overrides
            UNION ALL
            SELECT * FROM module_overrides
        ),
        override_adhoc_students AS (
            SELECT os.user_id AS student_id, TRUE AS active_in_section, o.assignment_id,
                   o.id AS override_id, date_trunc('minute', o.due_at) AS trunc_due_at,
                   o.due_at, o.set_type AS override_type, o.due_at_overridden,
                   o.unassign_item, 1 AS priority
            FROM overrides o
            INNER JOIN assignment_override_students os ON os.assignment_override_id = o.id
              AND os.workflow_state = 'active'
            WHERE o.set_type = 'ADHOC' AND os.user_id = ANY($3)
        ),
        override_groups_students AS (
            SELECT gm.user_id AS student_id, TRUE AS active_in_section, o.assignment_id,
                   o.id AS override_id, date_trunc('minute', o.due_at) AS trunc_due_at,
                   o.due_at, o.set_type AS override_type, o.due_at_overridden,
                   o.unassign_item, 2 AS priority
            FROM overrides o
            INNER JOIN groups g ON g.id = o.set_id
            INNER JOIN group_memberships gm ON gm.group_id = g.id
            WHERE o.set_type = 'Group' AND g.workflow_state <> 'deleted'
              AND gm.workflow_state = 'accepted' AND gm.user_id = ANY($3)
        ),
        override_sections_students AS (
            SELECT e.user_id AS student_id, {active_in_section_sql} AS active_in_section, o.assignment_id,
                   o.id AS override_id, date_trunc('minute', o.due_at) AS trunc_due_at,
                   o.due_at, o.set_type AS override_type, o.due_at_overridden,
                   o.unassign_item, 2 AS priority
            FROM overrides o
            INNER JOIN course_sections s ON s.id = o.set_id
            INNER JOIN enrollments e ON e.course_section_id = s.id
            WHERE o.set_type = 'CourseSection' AND s.workflow_state <> 'deleted'
              AND e.workflow_state NOT IN ('rejected', 'deleted')
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND e.user_id = ANY($3)
        ),
        override_course_students AS (
            SELECT e.user_id AS student_id, TRUE AS active_in_section, o.assignment_id,
                   o.id AS override_id, date_trunc('minute', o.due_at) AS trunc_due_at,
                   o.due_at, o.set_type AS override_type, o.due_at_overridden,
                   o.unassign_item, 2 AS priority
            FROM overrides o
            INNER JOIN enrollments e ON e.course_id = o.set_id
            WHERE o.set_type = 'Course'
              AND e.workflow_state NOT IN ('rejected', 'deleted')
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND e.user_id = ANY($3)
        ),
        override_everyonelse_students AS (
            SELECT e.user_id AS student_id, TRUE AS active_in_section, a.id AS assignment_id,
                   NULL::bigint AS override_id, date_trunc('minute', a.due_at) AS trunc_due_at,
                   a.due_at, 'Everyone Else'::varchar AS override_type, FALSE AS due_at_overridden,
                   FALSE AS unassign_item, 3 AS priority
            FROM models a
            INNER JOIN enrollments e ON e.course_id = a.context_id
            WHERE e.workflow_state NOT IN ('rejected', 'deleted')
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND e.user_id = ANY($3)
              AND a.only_visible_to_overrides IS NOT TRUE
              AND (NOT EXISTS (
                    SELECT 1 FROM modules m WHERE m.item_assignment_id = a.id AND m.id IS NOT NULL
                  ) OR EXISTS (
                    SELECT 1 FROM tags t, modules m
                    LEFT JOIN assignment_overrides o ON o.context_module_id = m.id AND o.workflow_state = 'active'
                    WHERE o.context_module_id IS NULL
                      AND a.id = COALESCE(t.content_id, t.quiz_assignment_id, t.discussion_assignment_id, t.wiki_assignment_id)
                      AND m.id = COALESCE(t.context_module_id, t.quiz_context_module_id, t.discussion_context_module_id, t.wiki_context_module_id)
                  ))
        ),
        override_adhoc_everyoneelse_students AS (
            SELECT * FROM override_everyonelse_students
            UNION ALL
            SELECT * FROM override_adhoc_students
        ),
        calculated_adhoc_overrides AS (
            SELECT DISTINCT ON (student_id, assignment_id) *
            FROM override_adhoc_everyoneelse_students
            ORDER BY student_id ASC, assignment_id ASC, active_in_section DESC, due_at_overridden DESC, priority ASC, due_at DESC NULLS FIRST
        ),
        override_group_section_students AS (
            SELECT * FROM calculated_adhoc_overrides WHERE unassign_item = FALSE
            UNION ALL
            SELECT * FROM override_groups_students
            UNION ALL
            SELECT * FROM override_sections_students
        ),
        calculated_group_section_overrides AS (
            SELECT DISTINCT ON (student_id, assignment_id) *
            FROM override_group_section_students
            ORDER BY student_id ASC, assignment_id ASC, active_in_section DESC, due_at_overridden DESC, priority ASC, due_at DESC NULLS FIRST
        ),
        override_all_students AS (
            SELECT * FROM calculated_group_section_overrides WHERE unassign_item = FALSE
            UNION ALL
            SELECT * FROM override_course_students
        ),
        calculated_overrides AS (
            SELECT DISTINCT ON (student_id, assignment_id) *
            FROM override_all_students
            ORDER BY student_id ASC, assignment_id ASC, active_in_section DESC, due_at_overridden DESC, priority ASC, due_at DESC NULLS FIRST
        ),
        course_and_account_grading_periods AS (
            SELECT DISTINCT ON (gp.id)
                gp.id,
                date_trunc('minute', gp.start_date) AS start_date,
                date_trunc('minute', gp.end_date) AS end_date,
                gpg.course_id,
                gpg.account_id
            FROM models a
            INNER JOIN courses c ON c.id = a.context_id
            INNER JOIN enrollment_terms term ON c.enrollment_term_id = term.id
            LEFT OUTER JOIN grading_period_groups gpg ON gpg.course_id = c.id OR gpg.id = term.grading_period_group_id
            LEFT OUTER JOIN grading_periods gp ON gp.grading_period_group_id = gpg.id
            WHERE gpg.workflow_state = 'active' AND gp.workflow_state = 'active'
        ),
        applied_grading_periods AS (
            SELECT * FROM course_and_account_grading_periods
            WHERE EXISTS (SELECT 1 FROM course_and_account_grading_periods WHERE course_id IS NOT NULL)
              AND course_id IS NOT NULL
            UNION ALL
            SELECT * FROM course_and_account_grading_periods
            WHERE NOT EXISTS (SELECT 1 FROM course_and_account_grading_periods WHERE course_id IS NOT NULL)
              AND account_id IS NOT NULL
        ),
        last_period AS (
            SELECT id FROM applied_grading_periods ORDER BY end_date DESC LIMIT 1
        )
        SELECT overrides.assignment_id, overrides.student_id,
               date_trunc('second', overrides.due_at) AS due_at,
               CASE
                 WHEN overrides.due_at IS NULL AND overrides.override_type <> 'Submission'
                   THEN (SELECT id FROM last_period)
                 ELSE periods.id
               END AS grading_period_id
        FROM calculated_overrides overrides
        LEFT OUTER JOIN applied_grading_periods periods
          ON periods.start_date < overrides.trunc_due_at AND overrides.trunc_due_at <= periods.end_date"
    );
    let mut rows: Vec<SlmEffectiveDueDate> = sqlx::query_as(&sql)
        .bind(assignment_ids)
        .bind(course_id)
        .bind(student_ids)
        .fetch_all(pool)
        .await?;
    // `ORDER BY student_id` on the course's shard sorts the stored keys.
    let login = crate::default_shard_id(pool).await?;
    let key = |id| crate::shards::stored_key(id, login, course_id);
    rows.sort_by_key(|r| (key(r.student_id), key(r.assignment_id)));
    Ok(rows)
}

fn generate_anonymous_id(existing: &mut HashSet<String>, assignment_id: i64, student_id: i64) -> String {
    const CHARS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let mut seed = (assignment_id as u64)
        .wrapping_mul(6364136223846793005)
        .wrapping_add((student_id as u64).wrapping_mul(1442695040888963407))
        ^ 0x9e3779b97f4a7c15;
    loop {
        let mut s = String::with_capacity(5);
        let mut x = seed;
        for _ in 0..5 {
            s.push(CHARS[(x % (CHARS.len() as u64)) as usize] as char);
            x /= CHARS.len() as u64;
        }
        if existing.insert(s.clone()) {
            return s;
        }
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    }
}

/// Synchronous port of `SubmissionLifecycleManager#recompute` for module override
/// updates in test mode (reuses `EffectiveDueDates` SQL + `grade_calculator::recompute_final_score`).
pub async fn recompute_slm_for_module_assignments(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    assignment_ids: &[i64],
    deprioritize_nonactive: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    recompute_slm(pool, course_id, root_account_id, assignment_ids, None, true, deprioritize_nonactive, false, now).await
}

/// `SubmissionLifecycleManager.recompute(assignment, update_grades:)` for every
/// student, synchronously (test mode's `delay_if_production`).
pub async fn recompute_slm_for_assignments(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    assignment_ids: &[i64],
    update_grades: bool,
    deprioritize_nonactive: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    recompute_slm(pool, course_id, root_account_id, assignment_ids, None, update_grades, deprioritize_nonactive, false, now).await
}

/// `SubmissionLifecycleManager.recompute` / `recompute_course` with explicit
/// `create_sub_assignment_submissions` (`true` when the caller wants Rails'
/// checkpoint branch and the course has `discussion_checkpoints` enabled).
#[allow(clippy::too_many_arguments)]
pub async fn recompute_slm_with_checkpoints(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    assignment_ids: &[i64],
    update_grades: bool,
    deprioritize_nonactive: bool,
    create_sub_assignment_submissions: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    recompute_slm(
        pool,
        course_id,
        root_account_id,
        assignment_ids,
        None,
        update_grades,
        deprioritize_nonactive,
        create_sub_assignment_submissions,
        now,
    )
    .await
}

/// `SubmissionLifecycleManager.recompute_users_for_course(user_ids, course, assignments)`
pub async fn recompute_slm_for_users(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    assignment_ids: &[i64],
    user_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    recompute_slm(pool, course_id, root_account_id, assignment_ids, Some(user_ids), false, false, false, now).await
}

/// `SubmissionLifecycleManager.recompute_users_for_course(user_ids, course,
/// assignments, update_grades: true)`
pub async fn recompute_slm_for_users_with_grades(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    assignment_ids: &[i64],
    user_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    recompute_slm(pool, course_id, root_account_id, assignment_ids, Some(user_ids), true, false, false, now).await
}

/// `perform_submission_upsert`'s rescues around the upsert transaction.
const SLM_UPSERT: &[(&str, &str)] = &[
    (crate::retriable::UNIQUE, "Unique record violation when creating new submissions"),
    (crate::retriable::DEADLOCK, "Deadlock when upserting submissions"),
];

#[allow(clippy::too_many_arguments)]
pub(crate) async fn recompute_slm(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    assignment_ids: &[i64],
    only_users: Option<&[i64]>,
    update_grades: bool,
    deprioritize_nonactive: bool,
    create_sub_assignment_submissions: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(());
    }

    let enr_counts: Vec<SlmEnrollmentCount> = sqlx::query_as(
        "SELECT user_id,
                COUNT(NULLIF(workflow_state NOT IN ('rejected', 'deleted'), FALSE)) AS accepted_count,
                COUNT(NULLIF(workflow_state IN ('completed'), FALSE)) AS prior_count
         FROM enrollments
         WHERE course_id = $1
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND ($2::int8[] IS NULL OR user_id = ANY($2))
         GROUP BY user_id",
    )
    .bind(course_id)
    .bind(only_users)
    .fetch_all(pool)
    .await?;

    let mut accepted_ids: Vec<i64> = Vec::new();
    let mut prior_ids: HashSet<i64> = HashSet::new();
    let mut deleted_ids: Vec<i64> = Vec::new();
    let mut all_non_deleted_ids: Vec<i64> = Vec::new();
    for r in enr_counts {
        if r.accepted_count > 0 {
            all_non_deleted_ids.push(r.user_id);
            if r.accepted_count == r.prior_count {
                prior_ids.insert(r.user_id);
            } else {
                accepted_ids.push(r.user_id);
            }
        } else {
            deleted_ids.push(r.user_id);
        }
    }

    let edd_rows: Vec<SlmEffectiveDueDate> = if all_non_deleted_ids.is_empty() {
        vec![]
    } else {
        effective_due_date_rows(pool, course_id, assignment_ids, &all_non_deleted_ids, deprioritize_nonactive).await?
    };

    let mut assigned_by_asg: HashMap<i64, HashSet<i64>> = HashMap::new();
    for r in &edd_rows {
        assigned_by_asg.entry(r.assignment_id).or_default().insert(r.student_id);
    }

    // Soft-delete unassigned active submissions
    {
        let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
        let stored_only_users = only_users.map(|u| scope.stored_slice(u)).transpose()?;
        for &aid in assignment_ids {
            let local_aid = scope.stored(aid)?;
            let assigned = assigned_by_asg.get(&aid);
            if assigned.is_none_or(HashSet::is_empty) && prior_ids.is_empty() {
                sqlx::query(
                    "UPDATE submissions
                     SET workflow_state = 'deleted', updated_at = $2
                     WHERE assignment_id = $1 AND workflow_state <> 'deleted'
                       AND ($3::int8[] IS NULL OR user_id = ANY($3))",
                )
                .bind(local_aid)
                .bind(now)
                .bind(stored_only_users.as_deref())
                .execute(&mut *scope.tx)
                .await?;
            } else {
                let deletable: Vec<i64> = accepted_ids
                    .iter()
                    .copied()
                    .filter(|uid| !assigned.is_some_and(|s| s.contains(uid)))
                    .collect();
                if !deletable.is_empty() {
                    sqlx::query(
                        "UPDATE submissions
                         SET workflow_state = 'deleted', updated_at = $3
                         WHERE assignment_id = $1 AND user_id = ANY($2) AND workflow_state <> 'deleted'",
                    )
                    .bind(local_aid)
                    .bind(scope.stored_slice(&deletable)?)
                    .bind(now)
                    .execute(&mut *scope.tx)
                    .await?;
                }
            }
        }

        if !deleted_ids.is_empty() {
            sqlx::query(
                "UPDATE submissions
                 SET workflow_state = 'deleted', updated_at = $3
                 WHERE assignment_id = ANY($1) AND user_id = ANY($2) AND workflow_state <> 'deleted'",
            )
            .bind(scope.stored_slice(assignment_ids)?)
            .bind(scope.stored_slice(&deleted_ids)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
        scope.tx.commit().await?;
    }

    if edd_rows.is_empty() {
        return Ok(());
    }

    let quiz_lti_ids: HashSet<i64> = sqlx::query_scalar::<_, i64>(
        "SELECT DISTINCT ct.context_id
         FROM content_tags ct
         INNER JOIN context_external_tools cet
           ON ct.content_type = 'ContextExternalTool' AND cet.id = ct.content_id
         WHERE ct.context_type = 'Assignment'
           AND ct.context_id = ANY($1)
           AND ct.workflow_state <> 'deleted'
           AND cet.tool_id = 'Quizzes 2'",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();

    let existing_anon_rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT assignment_id, anonymous_id
         FROM submissions
         WHERE assignment_id = ANY($1) AND anonymous_id IS NOT NULL",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?;
    let mut anon_by_asg: HashMap<i64, HashSet<String>> = HashMap::new();
    for (aid, anon) in existing_anon_rows {
        anon_by_asg.entry(aid).or_default().insert(anon);
    }

    let mut sub_by_parent: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut existing_sub_subs: HashSet<(i64, i64)> = HashSet::new();
    if create_sub_assignment_submissions {
        let cp_parents: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM assignments
             WHERE id = ANY($1)
               AND type = 'Assignment'
               AND COALESCE(has_sub_assignments, FALSE) = TRUE
               AND workflow_state <> 'deleted'",
        )
        .bind(assignment_ids)
        .fetch_all(pool)
        .await?;
        if !cp_parents.is_empty() {
            let sub_rows: Vec<(i64, i64)> = sqlx::query_as(
                "SELECT parent_assignment_id, id FROM assignments
                 WHERE parent_assignment_id = ANY($1)
                   AND type = 'SubAssignment'
                   AND workflow_state <> 'deleted'",
            )
            .bind(&cp_parents)
            .fetch_all(pool)
            .await?;
            for (pid, sid) in sub_rows {
                sub_by_parent.entry(pid).or_default().push(sid);
            }
            let sub_sub_rows: Vec<(i64, i64)> = sqlx::query_as(
                "SELECT DISTINCT sa.parent_assignment_id, s.user_id
                 FROM submissions s
                 INNER JOIN assignments sa ON sa.id = s.assignment_id
                 WHERE sa.parent_assignment_id = ANY($1)
                   AND sa.type = 'SubAssignment'
                   AND sa.workflow_state <> 'deleted'
                   AND s.workflow_state <> 'deleted'",
            )
            .bind(&cp_parents)
            .fetch_all(pool)
            .await?;
            existing_sub_subs = sub_sub_rows.into_iter().collect();
        }
    }

    let mut processed_pairs: HashSet<(i64, i64)> = HashSet::new();
    let mut values: Vec<(i64, i64, Option<crate::civil_date::WideTime>, Option<i64>, String, bool)> = Vec::new();
    for r in &edd_rows {
        if !processed_pairs.insert((r.assignment_id, r.student_id)) {
            continue;
        }
        let anon = generate_anonymous_id(
            anon_by_asg.entry(r.assignment_id).or_default(),
            r.assignment_id,
            r.student_id,
        );
        let is_qlti = quiz_lti_ids.contains(&r.assignment_id);
        if create_sub_assignment_submissions {
            if let Some(sub_ids) = sub_by_parent.get(&r.assignment_id) {
                if !existing_sub_subs.contains(&(r.assignment_id, r.student_id)) {
                    for &sub_id in sub_ids {
                        if processed_pairs.insert((sub_id, r.student_id)) {
                            values.push((sub_id, r.student_id, None, r.grading_period_id, anon.clone(), is_qlti));
                        }
                    }
                }
            }
        }
        values.push((r.assignment_id, r.student_id, r.due_at, r.grading_period_id, anon, is_qlti));
    }

    if values.is_empty() {
        return Ok(());
    }
    // SubmissionLifecycleManager's batch SQL stamps both statements with
    // PostgreSQL transaction time, independent of the request's Time.zone.now.
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    // Rails reads the students on the course's shard, so they come in
    // stored-id order there (a remote shard's own users first).
    values.sort_by_key(|v| (v.0, scope.stored(v.1).unwrap_or(v.1)));
    let local_course = scope.stored(course_id)?;
    let local_root = scope.stored(root_account_id)?;
    for (aid, student_id, due_at, grading_period_id, anon, is_qlti) in &values {
        let local_aid = scope.stored(*aid)?;
        let local_student = scope.stored(*student_id)?;
        let local_gp = scope.stored_opt(*grading_period_id)?;
        sqlx::query(
            "UPDATE submissions
             SET cached_due_date = $3,
                 grading_period_id = $4,
                 workflow_state = COALESCE(NULLIF(workflow_state, 'deleted'), (
                   CASE
                     WHEN submission_type = 'online_quiz' AND quiz_submission_id IS NOT NULL AND EXISTS (
                       SELECT 1 FROM quiz_submissions qs
                       WHERE quiz_submission_id = qs.id AND qs.workflow_state = 'pending_review'
                     ) THEN 'pending_review'
                     WHEN grade IS NOT NULL OR excused IS TRUE THEN 'graded'
                     WHEN submission_type = 'online_quiz' AND quiz_submission_id IS NOT NULL THEN 'pending_review'
                     WHEN submission_type IS NOT NULL AND submitted_at IS NOT NULL THEN 'submitted'
                     ELSE 'unsubmitted'
                   END
                 )),
                 anonymous_id = COALESCE(anonymous_id, $5),
                 cached_quiz_lti = $6,
                 updated_at = now() AT TIME ZONE 'UTC'
             WHERE assignment_id = $1 AND user_id = $2
               AND (
                 cached_due_date IS DISTINCT FROM $3
                 OR grading_period_id IS DISTINCT FROM $4
                 OR workflow_state = 'deleted'
                 OR anonymous_id IS NULL
                 OR cached_quiz_lti IS DISTINCT FROM $6
               )",
        )
        .bind(local_aid)
        .bind(local_student)
        .bind(*due_at)
        .bind(local_gp)
        .bind(anon)
        .bind(*is_qlti)
        .execute(&mut *scope.tx)
        .await
        .map_err(|e| crate::retriable::on(e, SLM_UPSERT))?;

        sqlx::query(
            "INSERT INTO submissions
               (assignment_id, user_id, workflow_state, created_at, updated_at, course_id,
                cached_due_date, grading_period_id, anonymous_id, cached_quiz_lti, root_account_id)
             SELECT $1, $2, 'unsubmitted', now() AT TIME ZONE 'UTC', now() AT TIME ZONE 'UTC',
                    $7, $3, $4, $5, $6, $8
             WHERE NOT EXISTS (
               SELECT 1 FROM submissions WHERE assignment_id = $1 AND user_id = $2
             )",
        )
        .bind(local_aid)
        .bind(local_student)
        .bind(*due_at)
        .bind(local_gp)
        .bind(anon)
        .bind(*is_qlti)
        .bind(local_course)
        .bind(local_root)
        .execute(&mut *scope.tx)
        .await
        .map_err(|e| crate::retriable::on(e, SLM_UPSERT))?;
    }
    scope.tx.commit().await?;

    // `admin_visible_student_enrollments`: no rejected, completed or deleted ones
    let visible_students: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments
         WHERE course_id = $1
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted')
           AND ($2::int8[] IS NULL OR user_id = ANY($2))",
    )
    .bind(course_id)
    .bind(only_users)
    .fetch_all(pool)
    .await?;

    if update_grades && !visible_students.is_empty() {
        crate::grade_calculator::recompute_final_score(
            pool,
            &visible_students,
            course_id,
            now,
            crate::grade_calculator::RecomputeOptions {
                deprioritize_nonactive_section_overrides: deprioritize_nonactive,
                ..Default::default()
            },
        )
        .await?;
    }
    Ok(())
}

// ============================================================================
// Wave 11: Conditional Release writes & stats
// ============================================================================

pub async fn assignment_ids_in_course(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM assignments
         WHERE context_type = 'Course' AND context_id = $1 AND id = ANY($2)",
    )
    .bind(course_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn insert_conditional_release_rule(
    conn: &mut PgConnection,
    course_id: i64,
    trigger_assignment_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<ConditionalReleaseRuleRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO conditional_release_rules
           (course_id, trigger_assignment_id, root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $4)
         RETURNING id, course_id, trigger_assignment_id, created_at, updated_at",
    )
    .bind(course_id)
    .bind(trigger_assignment_id)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn update_conditional_release_rule_trigger(
    conn: &mut PgConnection,
    rule_id: i64,
    trigger_assignment_id: i64,
    now: NaiveDateTime,
) -> Result<ConditionalReleaseRuleRow, sqlx::Error> {
    sqlx::query_as(
        "UPDATE conditional_release_rules
         SET trigger_assignment_id = $2, updated_at = $3
         WHERE id = $1
         RETURNING id, course_id, trigger_assignment_id, created_at, updated_at",
    )
    .bind(rule_id)
    .bind(trigger_assignment_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn insert_scoring_range(
    conn: &mut PgConnection,
    rule_id: i64,
    lower_bound: Option<f64>,
    upper_bound: Option<f64>,
    position: i32,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO conditional_release_scoring_ranges
           (rule_id, lower_bound, upper_bound, position, root_account_id, created_at, updated_at)
         VALUES ($1, $2::float8::numeric, $3::float8::numeric, $4, $5, $6, $6)
         RETURNING id",
    )
    .bind(rule_id)
    .bind(lower_bound)
    .bind(upper_bound)
    .bind(position)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn update_scoring_range(
    conn: &mut PgConnection,
    range_id: i64,
    lower_bound: Option<f64>,
    upper_bound: Option<f64>,
    position: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE conditional_release_scoring_ranges
         SET lower_bound = $2::float8::numeric, upper_bound = $3::float8::numeric,
             position = $4, updated_at = $5
         WHERE id = $1",
    )
    .bind(range_id)
    .bind(lower_bound)
    .bind(upper_bound)
    .bind(position)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn soft_delete_scoring_ranges_except(
    conn: &mut PgConnection,
    rule_id: i64,
    keep_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let del_ranges: Vec<i64> = sqlx::query_scalar(
        "UPDATE conditional_release_scoring_ranges
         SET deleted_at = $3, updated_at = $3
         WHERE rule_id = $1 AND deleted_at IS NULL AND NOT (id = ANY($2))
         RETURNING id",
    )
    .bind(rule_id)
    .bind(keep_ids)
    .bind(now)
    .fetch_all(&mut *conn)
    .await?;
    if !del_ranges.is_empty() {
        let del_sets: Vec<i64> = sqlx::query_scalar(
            "UPDATE conditional_release_assignment_sets
             SET deleted_at = $2, updated_at = $2
             WHERE scoring_range_id = ANY($1) AND deleted_at IS NULL
             RETURNING id",
        )
        .bind(&del_ranges)
        .bind(now)
        .fetch_all(&mut *conn)
        .await?;
        if !del_sets.is_empty() {
            sqlx::query(
                "UPDATE conditional_release_assignment_set_associations
                 SET deleted_at = $2, updated_at = $2
                 WHERE assignment_set_id = ANY($1) AND deleted_at IS NULL",
            )
            .bind(&del_sets)
            .bind(now)
            .execute(conn)
            .await?;
        }
    }
    Ok(())
}

pub async fn insert_assignment_set(
    conn: &mut PgConnection,
    scoring_range_id: i64,
    position: i32,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO conditional_release_assignment_sets
           (scoring_range_id, position, root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $4)
         RETURNING id",
    )
    .bind(scoring_range_id)
    .bind(position)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn update_assignment_set_position(
    conn: &mut PgConnection,
    set_id: i64,
    position: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE conditional_release_assignment_sets
         SET position = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(set_id)
    .bind(position)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn soft_delete_assignment_sets_except(
    conn: &mut PgConnection,
    scoring_range_id: i64,
    keep_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let del_sets: Vec<i64> = sqlx::query_scalar(
        "UPDATE conditional_release_assignment_sets
         SET deleted_at = $3, updated_at = $3
         WHERE scoring_range_id = $1 AND deleted_at IS NULL AND NOT (id = ANY($2))
         RETURNING id",
    )
    .bind(scoring_range_id)
    .bind(keep_ids)
    .bind(now)
    .fetch_all(&mut *conn)
    .await?;
    if !del_sets.is_empty() {
        sqlx::query(
            "UPDATE conditional_release_assignment_set_associations
             SET deleted_at = $2, updated_at = $2
             WHERE assignment_set_id = ANY($1) AND deleted_at IS NULL",
        )
        .bind(&del_sets)
        .bind(now)
        .execute(conn)
        .await?;
    }
    Ok(())
}

pub async fn insert_assignment_set_assoc(
    conn: &mut PgConnection,
    assignment_set_id: i64,
    assignment_id: i64,
    position: i32,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO conditional_release_assignment_set_associations
           (assignment_set_id, assignment_id, position, root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $5)
         RETURNING id",
    )
    .bind(assignment_set_id)
    .bind(assignment_id)
    .bind(position)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn update_assignment_set_assoc(
    conn: &mut PgConnection,
    assoc_id: i64,
    assignment_id: i64,
    position: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE conditional_release_assignment_set_associations
         SET assignment_id = $2, position = $3, updated_at = $4
         WHERE id = $1",
    )
    .bind(assoc_id)
    .bind(assignment_id)
    .bind(position)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn soft_delete_assignment_set_assocs_except(
    conn: &mut PgConnection,
    assignment_set_id: i64,
    keep_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE conditional_release_assignment_set_associations
         SET deleted_at = $3, updated_at = $3
         WHERE assignment_set_id = $1 AND deleted_at IS NULL AND NOT (id = ANY($2))",
    )
    .bind(assignment_set_id)
    .bind(keep_ids)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn active_scoring_range_ids_for_rule_conn(
    conn: &mut PgConnection,
    rule_id: i64,
) -> Result<HashSet<i64>, sqlx::Error> {
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM conditional_release_scoring_ranges
         WHERE rule_id = $1 AND deleted_at IS NULL",
    )
    .bind(rule_id)
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn active_assignment_set_ids_for_range_conn(
    conn: &mut PgConnection,
    range_id: i64,
) -> Result<HashSet<i64>, sqlx::Error> {
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM conditional_release_assignment_sets
         WHERE scoring_range_id = $1 AND deleted_at IS NULL",
    )
    .bind(range_id)
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn active_assoc_ids_for_set_conn(
    conn: &mut PgConnection,
    set_id: i64,
) -> Result<HashSet<i64>, sqlx::Error> {
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM conditional_release_assignment_set_associations
         WHERE assignment_set_id = $1 AND deleted_at IS NULL",
    )
    .bind(set_id)
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().collect())
}

#[derive(Clone, Debug, FromRow)]
pub struct CrStatsSubmissionRow {
    pub id: i64,
    pub user_id: i64,
    pub assignment_id: i64,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub submitted_at: Option<NaiveDateTime>,
}

pub async fn cr_stats_submissions(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    user_id: Option<i64>,
) -> Result<Vec<CrStatsSubmissionRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    if let Some(uid) = user_id {
        sqlx::query_as(
            "SELECT id, user_id, assignment_id, score, grade, submitted_at
             FROM submissions
             WHERE course_id = $1 AND assignment_id = ANY($2) AND user_id = $3
               AND workflow_state <> 'deleted'
             ORDER BY user_id ASC, id ASC",
        )
        .bind(course_id)
        .bind(assignment_ids)
        .bind(uid)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, user_id, assignment_id, score, grade, submitted_at
             FROM submissions
             WHERE course_id = $1 AND assignment_id = ANY($2)
               AND workflow_state <> 'deleted'
             ORDER BY user_id ASC, id ASC",
        )
        .bind(course_id)
        .bind(assignment_ids)
        .fetch_all(pool)
        .await
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct CrStatsAssignmentRow {
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub submission_types: Option<String>,
    pub grading_type: Option<String>,
    pub anonymous_grading: bool,
}

pub async fn cr_stats_assignments(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
) -> Result<HashMap<i64, CrStatsAssignmentRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<CrStatsAssignmentRow> = sqlx::query_as(
        "SELECT id, context_id, title, points_possible, submission_types, grading_type,
                COALESCE(anonymous_grading, FALSE) AS anonymous_grading
         FROM assignments
         WHERE context_type = 'Course' AND context_id = $1 AND id = ANY($2)",
    )
    .bind(course_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

#[derive(Clone, Debug, FromRow)]
pub struct CrStatsUserRow {
    pub id: i64,
    pub short_name: Option<String>,
    pub name: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_state: Option<String>,
}

pub async fn cr_stats_users(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<HashMap<i64, CrStatsUserRow>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<CrStatsUserRow> = sqlx::query_as(
        "SELECT id, short_name, name, avatar_image_url, avatar_state
         FROM users
         WHERE id = ANY($1)",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

/// Whether the course's serialized `settings` mention `key`.
pub async fn course_settings_mention(pool: &PgPool, course_id: i64, key: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT COALESCE(position($2 IN settings) > 0, false) FROM courses WHERE id = $1")
        .bind(course_id)
        .bind(key)
        .fetch_optional(pool)
        .await
        .map(|v| v.unwrap_or(false))
}

/// `ConditionalRelease::AssignmentSetAction.where(assignment_set_id:, student_id:).exists?`
/// (the default scope; deleted rows count).
pub async fn cr_assignment_set_action_exists(pool: &PgPool, set_id: i64, student_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM conditional_release_assignment_set_actions
                        WHERE assignment_set_id = $1 AND student_id = $2)",
    )
    .bind(set_id)
    .bind(student_id)
    .fetch_one(pool)
    .await
}

pub async fn cr_current_assignment_sets_for_students(
    pool: &PgPool,
    student_ids: &[i64],
    set_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if student_ids.is_empty() || set_ids.is_empty() {
        return Ok(vec![]);
    }
    let rows: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT DISTINCT ON (assignment_set_id, student_id)
                student_id, assignment_set_id, action
         FROM conditional_release_assignment_set_actions
         WHERE deleted_at IS NULL
           AND student_id = ANY($1)
           AND assignment_set_id = ANY($2)
         ORDER BY assignment_set_id, student_id, updated_at DESC",
    )
    .bind(student_ids)
    .bind(set_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter(|(_, _, a)| a == "assign")
        .map(|(sid, set_id, _)| (sid, set_id))
        .collect())
}

pub async fn cr_student_assigned_to_assignment(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    student_id: i64,
) -> Result<bool, sqlx::Error> {
    let has_sub: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM submissions s
            INNER JOIN enrollments e
              ON e.course_id = s.course_id AND e.user_id = s.user_id
            WHERE s.course_id = $1 AND s.assignment_id = $2 AND s.user_id = $3
              AND s.workflow_state <> 'deleted'
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND e.workflow_state NOT IN ('rejected', 'deleted')
         )",
    )
    .bind(course_id)
    .bind(assignment_id)
    .bind(student_id)
    .fetch_one(pool)
    .await?;
    Ok(has_sub)
}

// ============================================================================
// Wave 11: Module reorder, mark_as_done/not_done/mark_item_read & planner sync
// ============================================================================

pub async fn update_module_position_and_prereqs_conn(
    conn: &mut PgConnection,
    module_id: i64,
    position: i32,
    prerequisites: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE context_modules
         SET position = $2, prerequisites = $3, updated_at = $4
         WHERE id = $1",
    )
    .bind(module_id)
    .bind(position)
    .bind(prerequisites)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn update_progression_requirements_outdated(
    pool: &PgPool,
    prog_id: i64,
    requirements_met: &str,
    incomplete_requirements: &str,
    now: NaiveDateTime,
) -> Result<ProgressionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, prog_id).await?;
    let mut __res: ProgressionRow = {
    sqlx::query_as(
        "UPDATE context_module_progressions
         SET requirements_met = $2,
             incomplete_requirements = $3,
             current = FALSE,
             updated_at = $4,
             lock_version = lock_version + 1
         WHERE id = $1
         RETURNING id, context_module_id, user_id, requirements_met, workflow_state,
                   created_at, updated_at, collapsed, current_position, completed_at,
                   current, lock_version, evaluated_at, incomplete_requirements, root_account_id",
    )
    .bind(scope.stored(prog_id)?)
    .bind(requirements_met)
    .bind(incomplete_requirements)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_module_id = scope.returned_opt(__res.context_module_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn upsert_planner_override_completion(
    pool: &PgPool,
    user_id: i64,
    plannable_id: i64,
    plannable_type: &str,
    complete: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO planner_overrides
           (user_id, plannable_id, plannable_type, workflow_state, marked_complete, dismissed, created_at, updated_at)
         VALUES ($1, $2, $3, 'active', $4, $4, $5, $5)
         ON CONFLICT (plannable_type, plannable_id, user_id)
         DO UPDATE SET marked_complete = $4, dismissed = $4, updated_at = $5",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(plannable_id)?)
    .bind(plannable_type)
    .bind(complete)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `course.course_paces.published.exists?`
pub async fn course_has_published_paces(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM course_paces
                        WHERE course_id = $1 AND workflow_state = 'active'
                          AND published_at IS NOT NULL)",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `content_tags.link_settings` (jsonb) for a just-inserted tag.
pub async fn set_tag_link_settings(pool: &PgPool, tag_id: i64, json: &str) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, tag_id).await?;
    let __res = {
    sqlx::query("UPDATE content_tags SET link_settings = $2::jsonb WHERE id = $1")
        .bind(scope.stored(tag_id)?)
        .bind(json)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `course.assignments.where(id:)`: `(id, points_possible, workflow_state)`, any state.
pub async fn cr_course_assignments(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
) -> Result<Vec<(i64, Option<f64>, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, points_possible, workflow_state FROM assignments
         WHERE context_type = 'Course' AND context_id = $1 AND id = ANY($2)",
    )
    .bind(course_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `course.submissions.where(assignment_id:).for_user(user).in_workflow_state(:graded).posted`:
/// `assignment_id -> score`.
pub async fn cr_graded_posted_scores(
    pool: &PgPool,
    user_id: i64,
    assignment_ids: &[i64],
) -> Result<HashMap<i64, Option<f64>>, sqlx::Error> {
    let rows: Vec<(i64, Option<f64>)> = sqlx::query_as(
        "SELECT assignment_id, score FROM submissions
         WHERE user_id = $1 AND assignment_id = ANY($2)
           AND workflow_state = 'graded' AND posted_at IS NOT NULL
         ORDER BY id",
    )
    .bind(user_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// [`set_tag_link_settings`] inside a transaction.
pub async fn set_tag_link_settings_conn(
    conn: &mut PgConnection,
    tag_id: i64,
    json: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE content_tags SET link_settings = $2::jsonb WHERE id = $1")
        .bind(tag_id)
        .bind(json)
        .execute(conn)
        .await
        .map(drop)
}

/// Points a tag at another `ContextExternalTool` (`associate_external_tool`).
pub async fn set_tag_content_id_conn(
    conn: &mut PgConnection,
    tag_id: i64,
    content_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE content_tags SET content_id = $2 WHERE id = $1")
        .bind(tag_id)
        .bind(content_id)
        .execute(conn)
        .await
        .map(drop)
}

/// `courses.is_public`, and whether `settings` carries `overridden_course_visibility`
/// (which `course_visibility` prefers).
pub async fn course_is_public(pool: &PgPool, course_id: i64) -> Result<(bool, bool), sqlx::Error> {
    let v: Option<(Option<bool>, Option<String>)> =
        sqlx::query_as("SELECT is_public, settings FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_optional(pool)
            .await?;
    Ok(match v {
        Some((p, settings)) => (
            p == Some(true),
            settings.is_some_and(|s| s.contains("overridden_course_visibility")),
        ),
        None => (false, false),
    })
}

/// `ContextModule#content_tags_for`'s `target_assignment_ids`: assignments released by
/// rules whose trigger the user has submitted but not had graded, or whose graded
/// submission still has a pending `conditional_release_handler` progress.
pub async fn cr_pending_target_assignment_ids(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH graded AS (
           SELECT id, assignment_id FROM submissions
           WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
             AND ((score IS NOT NULL AND workflow_state = 'graded') OR excused = true)
         ), pending AS (
           SELECT g.assignment_id FROM graded g
           JOIN progresses p ON p.context_type = 'Submission' AND p.context_id = g.id
           WHERE p.tag = 'conditional_release_handler'
             AND p.workflow_state IN ('queued', 'running', 'waiting_for_external_tool')
         ), ungraded AS (
           SELECT assignment_id FROM submissions
           WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
             AND grade IS NULL AND submission_type IS NOT NULL
         ), live AS (
           SELECT r.id, r.trigger_assignment_id, a.assignment_id
           FROM conditional_release_rules r
           JOIN conditional_release_scoring_ranges sr ON sr.rule_id = r.id AND sr.deleted_at IS NULL
           JOIN conditional_release_assignment_sets s ON s.scoring_range_id = sr.id AND s.deleted_at IS NULL
           JOIN conditional_release_assignment_set_associations a
             ON a.assignment_set_id = s.id AND a.deleted_at IS NULL
           WHERE r.course_id = $1 AND r.deleted_at IS NULL
         )
         SELECT DISTINCT assignment_id FROM live
         WHERE assignment_id IS NOT NULL
           AND trigger_assignment_id IN (SELECT assignment_id FROM ungraded
                                         UNION SELECT assignment_id FROM pending)",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `DifferentiationTag::Converters::TagOverrideConverter#differentiation_tag_overrides_for`
/// on a module: active `Group` overrides whose group is non-collaborative,
/// as (override id, group id).
pub async fn module_tag_overrides(pool: &PgPool, module_id: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT o.id, o.set_id FROM assignment_overrides o
         JOIN groups g ON g.id = o.set_id
         WHERE o.context_module_id = $1 AND o.workflow_state = 'active'
           AND o.set_type = 'Group' AND g.non_collaborative = true
         ORDER BY o.id",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await
}

/// `group.users` for each group: memberships and users not deleted.
pub async fn groups_user_ids(pool: &PgPool, group_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT u.id FROM group_memberships m
         JOIN users u ON u.id = m.user_id
         WHERE m.group_id = ANY($1) AND m.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted'
         ORDER BY u.id",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

/// Users on any of a module's `ADHOC` overrides (`assignment_overrides.adhoc`,
/// any workflow state).
pub async fn module_adhoc_override_user_ids(pool: &PgPool, module_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT s.user_id FROM assignment_override_students s
         JOIN assignment_overrides o ON o.id = s.assignment_override_id
         WHERE o.context_module_id = $1 AND o.set_type = 'ADHOC'",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await
}

/// `AssignmentOverrideStudent.upsert_all` for a module override: no
/// callbacks, so `root_account_id` stays NULL.
pub async fn upsert_module_override_students(
    pool: &PgPool,
    module_id: i64,
    override_id: i64,
    student_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, module_id).await?;
    sqlx::query(
        "INSERT INTO assignment_override_students
           (assignment_override_id, context_module_id, user_id, workflow_state, created_at, updated_at)
         SELECT $1, $2, u, 'active', $4, $4 FROM unnest($3::bigint[]) AS u",
    )
    .bind(scope.stored(override_id)?)
    .bind(scope.stored(module_id)?)
    .bind(scope.stored_slice(student_ids)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}


fn escape_like_prefix(prefix: &str) -> String {
    let mut out = String::with_capacity(prefix.len() + 1);
    for ch in prefix.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

/// `Assignment.active.for_course(course_id).starting_with_title(prefix).pluck(:title)`.
pub async fn active_assignment_titles_starting_with(
    pool: &PgPool,
    course_id: i64,
    prefix: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let pattern = escape_like_prefix(prefix);
    sqlx::query_scalar(
        "SELECT title FROM assignments
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' AND type = 'Assignment'
           AND title ILIKE $2 ESCAPE '\\'",
    )
    .bind(course_id)
    .bind(pattern)
    .fetch_all(pool)
    .await
}

/// A duplicate source: (title, submission_types, wiki page exists, quiz exists).
pub async fn assignment_duplicate_source(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<Option<(String, Option<String>, bool, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.title, a.submission_types,
                EXISTS (SELECT 1 FROM wiki_pages w WHERE w.assignment_id = a.id AND w.workflow_state <> 'deleted'),
                EXISTS (SELECT 1 FROM quizzes q WHERE q.assignment_id = a.id AND q.workflow_state <> 'deleted')
         FROM assignments a
         WHERE a.id = $2 AND a.context_type = 'Course' AND a.context_id = $1",
    )
    .bind(course_id)
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// `context_module.content_tags.select(:id, :position)` (`order(position, title)`, deleted included).
pub async fn module_tag_id_positions(pool: &PgPool, module_id: i64) -> Result<Vec<(i64, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, position FROM content_tags WHERE context_module_id = $1 ORDER BY position, title",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await
}

/// `ContextModule.not_deleted.where(context_id:).starting_with_name(prefix).pluck(:name)`
/// (no `context_type` filter, as in Rails).
pub async fn module_names_starting_with(pool: &PgPool, context_id: i64, prefix: &str) -> Result<Vec<String>, sqlx::Error> {
    let pattern = escape_like_prefix(prefix);
    sqlx::query_scalar(
        "SELECT name FROM context_modules
         WHERE context_id = $1 AND workflow_state <> 'deleted' AND name ILIKE $2 ESCAPE '\\' AND name IS NOT NULL",
    )
    .bind(context_id)
    .bind(pattern)
    .fetch_all(pool)
    .await
}

/// `DiscussionTopic#posters`: distinct user_ids with active entries on a topic.
pub async fn discussion_topic_poster_ids(pool: &PgPool, topic_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM discussion_entries
         WHERE discussion_topic_id = $1 AND workflow_state = 'active' AND user_id IS NOT NULL",
    )
    .bind(topic_id)
    .fetch_all(pool)
    .await
}

/// The parent columns `PeerReviewSubAssignment` copies.
#[derive(Debug, sqlx::FromRow)]
pub struct PrParentFields {
    pub assignment_group_id: Option<i64>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub workflow_state: String,
    pub omit_from_final_grade: bool,
    pub peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub peer_review_count: Option<i32>,
    pub peer_reviews_due_at: Option<NaiveDateTime>,
    pub peer_reviews_assigned: bool,
    pub intra_group_peer_reviews: bool,
    pub anonymous_peer_reviews: bool,
    pub peer_review_submission_required: bool,
    pub peer_review_across_sections: bool,
    pub group_category_id: Option<i64>,
}

pub async fn pr_parent_fields(pool: &PgPool, id: i64) -> Result<Option<PrParentFields>, sqlx::Error> {
    sqlx::query_as(
        "SELECT assignment_group_id, title, description, workflow_state,
                COALESCE(omit_from_final_grade, false) AS omit_from_final_grade,
                COALESCE(peer_reviews, false) AS peer_reviews,
                COALESCE(automatic_peer_reviews, false) AS automatic_peer_reviews,
                peer_review_count, peer_reviews_due_at,
                COALESCE(peer_reviews_assigned, false) AS peer_reviews_assigned,
                COALESCE(intra_group_peer_reviews, false) AS intra_group_peer_reviews,
                COALESCE(anonymous_peer_reviews, false) AS anonymous_peer_reviews,
                COALESCE(peer_review_submission_required, true) AS peer_review_submission_required,
                COALESCE(peer_review_across_sections, true) AS peer_review_across_sections,
                group_category_id
         FROM assignments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn set_assignment_peer_review_count(pool: &PgPool, id: i64, count: Option<i32>) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE assignments SET peer_review_count = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(count)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `new_peer_review_sub.duplicate_of = original; save!`.
pub async fn set_assignment_duplicate_of(pool: &PgPool, id: i64, of: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE assignments SET duplicate_of_id = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(scope.stored(of)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Whether a module item's content has an `estimated_durations` row.
pub async fn content_has_estimated_duration(pool: &PgPool, content_type: &str, id: i64) -> Result<bool, sqlx::Error> {
    let col = match content_type {
        "Assignment" => "assignment_id",
        "WikiPage" => "wiki_page_id",
        "DiscussionTopic" => "discussion_topic_id",
        "Quizzes::Quiz" => "quiz_id",
        "Attachment" => "attachment_id",
        _ => return Ok(false),
    };
    sqlx::query_scalar(&format!("SELECT EXISTS (SELECT 1 FROM estimated_durations WHERE {col} = $1)"))
        .bind(id)
        .fetch_one(pool)
        .await
}

/// The `courses.horizon_course` column (`horizon_course?` also needs the account flag).
pub async fn course_horizon_column(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT COALESCE(horizon_course, false) FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_one(pool)
        .await
}

/// `course.discussion_topics.active.where(pinned: true).maximum(:position)`.
pub async fn max_active_pinned_topic_position(pool: &PgPool, course_id: i64) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT MAX(position) FROM discussion_topics
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' AND pinned",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// (id, context_type, context_id, file_state) for attachments.
pub async fn attachment_contexts(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, String, i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, file_state FROM attachments WHERE id = ANY($1) ORDER BY id",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `AttachmentAssociation.insert_all` (no `context_concern`).
pub async fn insert_attachment_associations(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    attachment_ids: &[i64],
    user_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if attachment_ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;    sqlx::query(
        "INSERT INTO attachment_associations
           (attachment_id, context_id, context_type, root_account_id, user_id, created_at, updated_at)
         SELECT a, $2, $1, $5, $4, $6, $6 FROM unnest($3::bigint[]) AS a",
    )
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(scope.stored_slice(attachment_ids)?)
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn topic_title(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT title FROM discussion_topics WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// The newest version: (id, yaml).
pub async fn latest_version(pool: &PgPool, versionable_type: &str, id: i64) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, yaml FROM versions WHERE versionable_type = $1 AND versionable_id = $2
         ORDER BY number DESC LIMIT 1",
    )
    .bind(versionable_type)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn set_version_yaml(pool: &PgPool, version_id: i64, yaml: &str) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, version_id).await?;
    sqlx::query("UPDATE versions SET yaml = $2 WHERE id = $1")
        .bind(scope.stored(version_id)?)
        .bind(yaml)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// (attachment_id, context_id, root_account_id, user_id, created_at), by id.
pub async fn attachment_associations_for(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<(Option<i64>, Option<i64>, Option<i64>, Option<i64>, NaiveDateTime)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT attachment_id, context_id, root_account_id, user_id, created_at FROM attachment_associations
         WHERE context_type = $1 AND context_id = $2 ORDER BY id",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

/// `result.estimated_duration = EstimatedDuration.new(duration: original.duration.iso8601)`.
pub async fn copy_estimated_duration(
    pool: &PgPool,
    column: &str,
    src_id: i64,
    new_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let col = match column {
        "assignment_id" | "wiki_page_id" => column,
        _ => return Ok(()),
    };

    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;    sqlx::query(&format!(
        "INSERT INTO estimated_durations ({col}, duration, root_account_id, created_at, updated_at)
         SELECT $2, duration, $3, $4, $4 FROM estimated_durations WHERE {col} = $1 LIMIT 1"
    ))
    .bind(scope.stored(src_id)?)
    .bind(scope.stored(new_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `result.assignment = copy` on a new topic: `assignment_id` and `old_assignment_id`.
pub async fn link_topic_assignment(pool: &PgPool, topic_id: i64, assignment_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE discussion_topics SET assignment_id = $2, old_assignment_id = $2 WHERE id = $1")
        .bind(scope.stored(topic_id)?)
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// A checkpoint `duplicate` recreates through the creator service.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PlainCheckpoint {
    pub id: i64,
    pub tag: String,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
}

/// AbstractAssignment#duplicate passes only the active SubAssignment
/// rows' everyone dates to the discussion checkpoint creator. Neither
/// overrides nor child estimated durations are part of that input.
pub async fn discussion_checkpoints_to_copy(
    pool: &PgPool,
    parent_id: i64,
) -> Result<Option<Vec<PlainCheckpoint>>, sqlx::Error> {
    let parent: bool = sqlx::query_scalar(
        "SELECT COALESCE(has_sub_assignments, false) FROM assignments WHERE id = $1",
    )
    .bind(parent_id)
    .fetch_one(pool)
    .await?;
    if !parent {
        return Ok(None);
    }
    let rows = sqlx::query_as(
        "SELECT id, sub_assignment_tag AS tag, points_possible, due_at, unlock_at, lock_at FROM assignments
         WHERE parent_assignment_id = $1 AND type = 'SubAssignment' AND workflow_state <> 'deleted'",
    )
    .bind(parent_id)
    .fetch_all(pool)
    .await?;
    Ok(Some(rows))
}

/// Local module items of affected assignments, including their quiz, page
/// and discussion tags. The response preserves assignment and item order.
pub async fn cr_affected_tags(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<(i64, i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, m.id, t.id
           FROM content_tags t
           JOIN context_modules m ON m.id = t.context_module_id
           LEFT JOIN discussion_topics d ON t.content_type = 'DiscussionTopic' AND d.id = t.content_id
           LEFT JOIN quizzes q ON t.content_type IN ('Quizzes::Quiz','Quiz') AND q.id = t.content_id
           LEFT JOIN wiki_pages w ON t.content_type = 'WikiPage' AND w.id = t.content_id
           JOIN assignments a ON a.id = CASE WHEN t.content_type = 'Assignment' THEN t.content_id
               ELSE COALESCE(d.assignment_id, q.assignment_id, w.assignment_id) END
          WHERE m.context_type = 'Course' AND m.context_id = $1 AND m.workflow_state = 'active'
            AND a.id = ANY($2) AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
          ORDER BY m.position, t.position, t.id",
    )
    .bind(course_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// ContextModuleProgression#mark_as_outdated! uses update_all, including
/// when current is already false. Reload the optimistic lock for evaluate.
pub async fn cr_mark_outdated(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE context_module_progressions SET current = FALSE, lock_version = COALESCE(lock_version, 0) + 1 WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// ConditionalRelease::AssignmentSetAction.create_from_sets: repeating the
/// same choice touches the matching action instead of inserting a duplicate.
pub async fn cr_record_selection(
    pool: &PgPool,
    student: i64,
    chosen: i64,
    previous: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    cr_record_actions(pool, student, student, "select_assignment_set", &[chosen], previous, now).await
}

pub async fn cr_record_actions(
    pool: &PgPool,
    student: i64,
    actor: i64,
    source: &str,
    selected: &[i64],
    previous: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, student).await?;
    for (action, sets) in [("assign", selected), ("unassign", previous)] {
        for &set in sets {
            sqlx::query(
                "WITH touched AS (
                   UPDATE conditional_release_assignment_set_actions SET updated_at = $4
                    WHERE assignment_set_id = $1 AND actor_id = $5 AND student_id = $2
                      AND action = $3 AND source = $6 AND deleted_at IS NULL RETURNING id
                 ) INSERT INTO conditional_release_assignment_set_actions
                       (assignment_set_id, actor_id, student_id, action, source, root_account_id, created_at, updated_at)
                   SELECT id, $5, $2, $3, $6, root_account_id, $4, $4
                     FROM conditional_release_assignment_sets
                    WHERE id = $1 AND NOT EXISTS (SELECT 1 FROM touched)",
            )
            .bind(set)
            .bind(scope.stored(student)?)
            .bind(action)
            .bind(now)
            .bind(scope.stored(actor)?)
            .bind(source)
            .execute(&mut *scope.tx)
            .await?;
        }
    }
    scope.tx.commit().await
}

/// ContextModule#duplicate_content_tag_base_model. Copy the fields Rails
/// whitelists, including NULL content ids and outcome alignment metadata.
/// Files and tools keep their reference. A deep copy supplies its new id
/// and title instead.
pub async fn duplicate_module_tag(
    pool: &PgPool,
    source_id: i64,
    module_id: i64,
    copy: Option<(i64, &str)>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, module_id).await?;
    let raw: i64 = sqlx::query_scalar(
        "INSERT INTO content_tags
           (content_id, content_type, context_id, context_type, url, new_tab, title, tag_type,
            position, indent, learning_outcome_id, context_code, mastery_score, workflow_state,
            comments, context_module_id, root_account_id, created_at, updated_at)
         SELECT COALESCE($3, content_id), content_type, context_id, context_type, url, new_tab,
                COALESCE($4, title), tag_type, position, indent, learning_outcome_id, context_code,
                mastery_score, 'unpublished', '', $2, root_account_id, $5, $5
         FROM content_tags WHERE id = $1 RETURNING id",
    )
    .bind(scope.stored(source_id)?)
    .bind(scope.stored(module_id)?)
    .bind(scope.stored_opt(copy.map(|c| c.0))?)
    .bind(copy.map(|c| c.1))
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    let ret = scope.returned(raw)?;
    scope.tx.commit().await?;
    Ok(ret)
}

/// ContentTag#duplicate_able? for the Assignment content type.
pub async fn assignment_can_duplicate(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM assignments a WHERE a.id = $1
             AND 'online_quiz' <> ALL(string_to_array(COALESCE(a.submission_types, ''), ','))
             AND NOT ('external_tool' = ANY(string_to_array(a.submission_types, ',')) AND EXISTS (
                SELECT 1 FROM content_tags t
                LEFT JOIN context_external_tools et ON et.id = t.content_id
                WHERE t.context_type = 'Assignment' AND t.context_id = a.id
                  AND t.content_type = 'ContextExternalTool' AND t.workflow_state <> 'deleted'
                  AND et.tool_id IS DISTINCT FROM 'Quizzes 2'
             ))
        )",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}
