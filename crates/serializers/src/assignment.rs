//! `Api::V1::Assignment#assignment_json`, `#assignments_json`, and
//! `Api::V1::AssignmentOverride#assignment_override_json` (`lib/api/v1/assignment.rb`,
//! `lib/api/v1/assignment_override.rb`), plus `AssignmentRows` batch preloader.

use std::collections::hash_map::RandomState;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};

use canvas_db::serializer_assignment_rows::{self as adb, SimpleVal};
use canvas_db::serializer_rows as db;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_db::civil_date::WideTime;
use canvas_db::quizzes_store::GradingPeriodRow;
use chrono::{NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use crate::avatar::{b64url_nopad, hmac_sha1_hex, hmac_sha256_bytes};
use crate::discussion::{DiscussionNeed, DiscussionRows, DiscussionView, TopicArgs};
use crate::locked_for::{ContextModuleLock, LockInfo, locked_json};
use crate::submission::{SubmissionArgs, assignment_expects_submission, assignment_new_quizzes_anonymous_participants};
use crate::{Json, Need, Rows, ProjectionError, View, opt, time};

pub fn trunc_seconds(dt: NaiveDateTime) -> NaiveDateTime {
    dt.with_second(0).and_then(|d| d.with_nanosecond(0)).unwrap_or(dt)
}

pub fn grading_period_is_closed(gp: &GradingPeriodRow, now: NaiveDateTime) -> bool {
    let close = gp.close_date.unwrap_or(gp.end_date);
    now > close
}

pub fn grading_period_in_date_range(gp: &GradingPeriodRow, date: impl Into<WideTime>) -> bool {
    let date = date.into();
    let d = date.with_clock(trunc_seconds(date.representative));
    WideTime::from(trunc_seconds(gp.start_date)) < d && d <= trunc_seconds(gp.end_date).into()
}

/// Exact port of `GradingPeriodHelper.date_in_closed_grading_period?(date, periods)`.
pub fn date_in_closed_grading_period(
    date: Option<impl Into<WideTime>>,
    periods: &[GradingPeriodRow],
    now: NaiveDateTime,
) -> bool {
    if periods.is_empty() {
        return false;
    }
    match date {
        None => periods
            .iter()
            .max_by_key(|p| p.end_date)
            .is_some_and(|p| grading_period_is_closed(p, now)),
        Some(d) => {
            let d = d.into();
            periods.iter().any(|p| grading_period_in_date_range(p, d) && grading_period_is_closed(p, now))
        }
    }
}

const ALL_DATES_LIMIT: usize = 25;

/// What an assignment/submission/assignment_group/avatar serializer batch needs loaded.
#[derive(Clone, Debug, Default)]
pub struct AssignmentNeed {
    pub course: Option<i64>,
    pub assignments: Vec<i64>,
    pub assignment_groups: Vec<i64>,
    pub submissions: Vec<i64>,
    pub users: Vec<i64>,
    pub viewer: Option<i64>,
    pub include_needs_grading: bool,
    pub include_needs_grading_by_section: bool,
    pub include_visibility: bool,
    pub include_score_statistics: bool,
    pub include_peer_review: bool,
    pub include_avatars_for_users: Vec<i64>,
}

/// What `AssignmentsHelper#due_at` prints for an assignment.
#[derive(Clone, Debug, PartialEq)]
pub enum DueAtLabel {
    Multiple,
    Single(Option<WideTime>),
}

/// Preloaded rows for assignment, submission, assignment_group, locked_for, and avatar serializers.
#[derive(Default)]
pub struct AssignmentRows {
    pub base: Rows,
    pub assignments: HashMap<i64, adb::Assignment>,
    pub duplicate_of: HashMap<i64, adb::DuplicateOf>,
    pub assignment_groups: HashMap<i64, adb::AssignmentGroup>,
    pub submissions: HashMap<i64, adb::Submission>,
    pub submission_versions: HashMap<i64, i32>,
    pub submissions_with_originality_reports: HashSet<i64>,
    /// `quiz_submission_id` -> `Submission#quiz_submission_version` (missing: no such row).
    pub quiz_submission_version: HashMap<i64, Result<Option<i32>, String>>,
    /// `quiz_submission_id`s whose quiz submission is `completed?` (complete or pending_review).
    pub quiz_submissions_completed: HashSet<i64>,
    /// Assignments with an `assignment_configuration_tool_lookups` row, loaded when a
    /// submission has `turnitin_data`.
    pub assignments_with_tool_lookups: HashSet<i64>,
    pub overrides: Vec<adb::AssignmentOverride>,
    /// `include[]=overrides` reads the association; set when `overrides` was
    /// emptied to model a preload that missed (see `assignments_api#index`).
    pub association_overrides: Option<Vec<adb::AssignmentOverride>>,
    /// `override_id` -> active student user_ids.
    pub override_students: HashMap<i64, Vec<i64>>,
    pub rubric_associations: HashMap<i64, adb::RubricAssociation>,
    pub rubrics: HashMap<i64, adb::Rubric>,
    pub parsed_rubrics: HashMap<i64, Result<Vec<adb::RubricCriterion>, String>>,
    pub learning_outcome_guids: HashMap<i64, Option<String>>,
    pub quizzes: HashMap<i64, adb::Quiz>,
    pub discussion_topics: HashMap<i64, adb::DiscussionTopic>,
    pub wiki_pages: HashMap<i64, i64>,
    pub external_tool_tags: HashMap<i64, adb::ExternalToolTag>,
    pub quiz_lti_tool_ids: HashSet<i64>,
    pub resource_links: HashMap<(i64, String), adb::LtiResourceLink>,
    /// `(content_type, content_id)` -> module tags in `id` order.
    pub module_tags: HashMap<(String, i64), Vec<adb::ContextModuleTag>>,
    pub context_modules: HashMap<i64, adb::ContextModule>,
    /// Module tag id -> locked, for tags gated by prerequisites or sequential progress
    /// (computed by the caller from progressions); loaded on demand.
    pub module_tag_locks: Option<HashMap<i64, bool>>,
    /// The controller batches full submission_json only for visible assignments
    /// (read_state can write). Keep the array/scalar shape and grade statistics.
    pub defer_submissions: bool,
    pub score_statistics: HashMap<i64, adb::ScoreStatistic>,
    pub post_policies: Vec<adb::PostPolicy>,
    pub groups: HashMap<i64, adb::GroupRow>,
    /// `(user_id, group_category_id)` -> `(group_id, group_name)`.
    pub user_category_groups: HashMap<(i64, i64), (i64, Option<String>)>,
    pub counts: HashMap<i64, adb::AssignmentCounts>,
    pub course_extras: HashMap<i64, adb::CourseExtras>,
    pub active_section_counts: HashMap<i64, i64>,
    pub freezer_attributes: Vec<&'static str>,
    pub rubric_guids: HashMap<i64, Vec<String>>,
    pub durations: HashMap<i64, adb::AssignmentDuration>,
    pub active_plugins: HashSet<String>,
    pub vericite: Option<String>,
    pub has_brand_overrides: bool,
    pub needs_grading_counts: HashMap<i64, i64>,
    pub needs_grading_by_section: HashMap<i64, Vec<(i64, i64)>>,
    pub course_students: HashMap<i64, Vec<i64>>,
    pub visible_students: HashMap<i64, Vec<i64>>,
    pub profile_pics: HashMap<i64, Vec<adb::ProfilePicAttachment>>,
    pub peer_review_subs: HashMap<i64, i64>,
    pub sub_assignments: HashMap<i64, Vec<i64>>,
    pub course_peer_review_enabled: HashSet<i64>,
    pub assignments_with_peer_review_subs: HashSet<i64>,
    pub viewer_has_assigned_assessments: bool,
    pub viewer_assessment_requests: HashMap<i64, Vec<adb::AssessmentRequestRow>>,
    pub account_turnitin: HashMap<i64, adb::AccountTurnitinRow>,
    pub in_closed_grading_period: HashSet<i64>,
    pub grading_periods: HashMap<i64, Vec<GradingPeriodRow>>,
    pub group_in_closed_grading_period: HashSet<i64>,
    pub discussion_rows: Option<Box<DiscussionRows>>,
    /// Discussion checkpoint rows a submissions route preloads; required for checkpoint responses.
    pub checkpoints: Option<Box<crate::submission::CheckpointRows>>,
    /// Blueprint child content restrictions YAML keyed by `migration_id`.
    pub mc_child_restrictions: HashMap<String, Option<String>>,
    /// Blueprint master template restrictions YAML keyed by `(course_id, content_type, content_id)`.
    pub mc_master_restrictions: HashMap<(i64, String, i64), Option<String>>,
    /// Observed student IDs for `viewer` in `course` (for observer differentiated assignment visibility).
    pub observed_students: Vec<i64>,
}

fn random_uuid_v4() -> String {
    let mut b = [0u8; 16];
    let s1 = RandomState::new();
    let mut h1 = s1.build_hasher();
    h1.write_u8(1);
    let a = h1.finish().to_le_bytes();
    let s2 = RandomState::new();
    let mut h2 = s2.build_hasher();
    h2.write_u8(2);
    let c = h2.finish().to_le_bytes();
    b[..8].copy_from_slice(&a);
    b[8..].copy_from_slice(&c);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// Resolve `Account#turnitin_settings` truthiness along the account chain starting at `account_id`.
pub fn account_chain_turnitin_enabled(
    accounts: &HashMap<i64, adb::AccountTurnitinRow>,
    account_id: i64,
) -> bool {
    let mut cur = Some(account_id);
    let mut visited = Vec::new();
    while let Some(aid) = cur {
        if visited.contains(&aid) {
            break;
        }
        visited.push(aid);
        let Some(row) = accounts.get(&aid) else {
            break;
        };
        let has_id = row.turnitin_account_id.as_deref().is_some_and(|s| !s.is_empty());
        let has_secret = row.turnitin_crypted_secret.as_deref().is_some_and(|s| !s.is_empty());
        if has_id && has_secret {
            return Settings::parse(row.settings.as_deref()).truthy("enable_turnitin");
        }
        cur = row.parent_account_id;
    }
    false
}

/// Resolve `Account#closest_turnitin_originality` along the account chain (default `"immediate"`).
pub fn account_chain_closest_turnitin_originality(
    accounts: &HashMap<i64, adb::AccountTurnitinRow>,
    account_id: i64,
) -> String {
    let mut cur = Some(account_id);
    let mut visited = Vec::new();
    while let Some(aid) = cur {
        if visited.contains(&aid) {
            break;
        }
        visited.push(aid);
        let Some(row) = accounts.get(&aid) else {
            break;
        };
        if let Some(orig) = row.turnitin_originality.as_deref().filter(|s| !s.is_empty()) {
            return orig.to_string();
        }
        cur = row.parent_account_id;
    }
    "immediate".to_string()
}

fn turnitin_val_to_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().map_or(false, |i| i != 0),
        Value::String(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "t" | "yes" | "y" | "on"
        ),
        _ => false,
    }
}

/// Assignment#turnitin_settings, before the API coerces the flags and
/// rewrites the exclude keys. Active Record JSON uses these raw values.
pub fn turnitin_settings(
    raw_yaml: Option<&str>,
    default_originality: &str,
) -> Result<Map<String, Value>, ProjectionError> {
    let parsed = yaml_hash_to_json_value(raw_yaml)?;
    let settings: Map<String, Value> = match parsed {
        Value::Object(m) if !m.is_empty() => m,
        _ => {
            let mut m = Map::new();
            m.insert(
                "originality_report_visibility".into(),
                Value::String(default_originality.to_string()),
            );
            m.insert("s_paper_check".into(), Value::String("1".into()));
            m.insert("internet_check".into(), Value::String("1".into()));
            m.insert("journal_check".into(), Value::String("1".into()));
            m.insert("exclude_biblio".into(), Value::String("1".into()));
            m.insert("exclude_quoted".into(), Value::String("1".into()));
            m.insert("exclude_type".into(), Value::String("0".into()));
            m.insert("exclude_value".into(), Value::String(String::new()));
            m.insert("submit_papers_to".into(), Value::String("1".into()));
            m
        }
    };
    Ok(settings)
}

/// `Api::V1::Assignment#turnitin_settings_json` (`lib/api/v1/assignment.rb:577-594`).
pub fn build_turnitin_settings_json(
    raw_yaml: Option<&str>,
    default_originality: &str,
) -> Result<Map<String, Value>, ProjectionError> {
    let mut settings = turnitin_settings(raw_yaml, default_originality)?;
    for key in [
        "s_paper_check",
        "internet_check",
        "journal_check",
        "exclude_biblio",
        "exclude_quoted",
        "submit_papers_to",
    ] {
        let b = settings.get(key).is_some_and(turnitin_val_to_bool);
        settings.insert(key.into(), Value::Bool(b));
    }
    let ex_type = settings.shift_remove("exclude_type");
    let ex_type_val = match ex_type.as_ref().and_then(|v| v.as_str()) {
        Some("1") => Value::String("words".into()),
        Some("2") => Value::String("percent".into()),
        _ => Value::Null,
    };
    settings.insert("exclude_small_matches_type".into(), ex_type_val);

    let ex_val = settings.shift_remove("exclude_value");
    let ex_val_json = match ex_val {
        Some(Value::Number(n)) => Value::Number(n),
        Some(Value::String(s)) if !s.trim().is_empty() => {
            let trimmed = s.trim();
            let n: i64 = trimmed
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect::<String>()
                .parse()
                .unwrap_or(0);
            Value::Number(n.into())
        }
        _ => Value::Null,
    };
    settings.insert("exclude_small_matches_value".into(), ex_val_json);

    const ALLOWED: &[&str] = &[
        "originality_report_visibility",
        "s_paper_check",
        "internet_check",
        "journal_check",
        "exclude_biblio",
        "exclude_quoted",
        "exclude_small_matches_type",
        "exclude_small_matches_value",
        "submit_papers_to",
    ];
    let mut out = Map::new();
    for key in ALLOWED {
        if let Some(v) = settings.get(*key) {
            out.insert((*key).to_string(), v.clone());
        }
    }
    Ok(out)
}

/// VeriCite shares the assignment's Turnitin column but has separate
/// plugin defaults and a smaller set of keys exposed by the API.
pub fn vericite_settings_json(raw: Option<&str>, plugin: Option<&str>) -> Result<Value, ProjectionError> {
    let stored = yaml_hash_to_json_value(raw)?;
    let defaults = yaml_hash_to_json_value(plugin)?;
    let use_defaults = stored.as_object().is_none_or(Map::is_empty);
    let mut out = Map::new();
    let visibility = if use_defaults {
        Some(defaults.get("release_to_students").filter(|v| !v.is_null()).cloned().unwrap_or(json!("immediate")))
    } else {
        stored.get("originality_report_visibility").cloned()
    };
    if let Some(value) = visibility {
        out.insert("originality_report_visibility".into(), value);
    }
    for (field, setting) in [("exclude_quoted", "exclude_quotes"), ("exclude_self_plag", "exclude_self_plag"), ("store_in_index", "store_in_index")] {
        let enabled = if use_defaults {
            defaults.get(setting).is_none_or(turnitin_val_to_bool)
        } else {
            stored.get(field).is_some_and(turnitin_val_to_bool)
        };
        out.insert(field.into(), json!(enabled));
    }
    Ok(Value::Object(out))
}

fn uniq(ids: impl IntoIterator<Item = i64>) -> Vec<i64> {
    ids.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

impl AssignmentRows {
    /// The module tags `locked_by_module_item?` checks for `a` (its quiz or topic for those types).
    pub fn modulable_tags(&self, a: &adb::Assignment) -> Option<&[adb::ContextModuleTag]> {
        let (ct, cid) = match a.submission_types.as_deref() {
            Some("online_quiz") => ("Quizzes::Quiz", self.quizzes.get(&a.id)?.id),
            Some("discussion_topic") => ("DiscussionTopic", self.discussion_topics.get(&a.id)?.id),
            _ => ("Assignment", a.id),
        };
        Some(
            self
                .module_tags
                .get(&(ct.to_string(), cid))
                .map(Vec::as_slice)
                .unwrap_or(&[]),
        )
    }

    /// Loads every table needed for the request in fixed batch queries.
    pub async fn load(
        pool: &canvas_db::PgPool,
        need: &AssignmentNeed,
        domain_root: i64,
        now: NaiveDateTime,
    ) -> Result<AssignmentRows, canvas_db::Error> {
        Self::load_with_courses(pool, need, domain_root, now, &[]).await
    }

    /// A compound response can link to courses without an assignment,
    /// for example a final-grade override in a grade change audit.
    pub async fn load_with_courses(
        pool: &canvas_db::PgPool,
        need: &AssignmentNeed,
        domain_root: i64,
        now: NaiveDateTime,
        linked_courses: &[i64],
    ) -> Result<AssignmentRows, canvas_db::Error> {
        let mut r = AssignmentRows::default();

        // 1. Submissions first (to discover their assignment_ids and user_ids).
        let sub_ids = uniq(need.submissions.iter().copied());
        let subs = adb::submissions(pool, &sub_ids).await?;
        let mut asg_ids = uniq(
            need.assignments
                .iter()
                .copied()
                .chain(subs.iter().map(|s| s.assignment_id)),
        );

        // 2. Peer review & checkpoint sub-assignments.
        if !asg_ids.is_empty() {
            for (parent, sub) in adb::peer_review_sub_assignments(pool, &asg_ids).await? {
                r.peer_review_subs.insert(parent, sub);
                asg_ids.push(sub);
            }
            asg_ids = uniq(asg_ids);
        }
        if !asg_ids.is_empty() {
            for (parent, sub) in adb::sub_assignments_for_parents(pool, &asg_ids).await? {
                r.sub_assignments.entry(parent).or_default().push(sub);
                asg_ids.push(sub);
            }
            asg_ids = uniq(asg_ids);
        }

        // 3. Assignments & assignment_groups.
        let asgs = adb::assignments(pool, &asg_ids).await?;
        let group_ids = uniq(need.assignment_groups.iter().copied());
        let ags = adb::assignment_groups(pool, &group_ids).await?;

        let dup_ids = uniq(asgs.iter().filter_map(|a| a.duplicate_of_id));
        for d in adb::duplicate_of_targets(pool, &dup_ids).await? {
            r.duplicate_of.insert(d.id, d);
        }

        let course_ids = uniq(
            need.course
                .into_iter()
                .chain(asgs.iter().map(|a| a.context_id))
                .chain(ags.iter().map(|g| g.context_id))
                .chain(subs.iter().map(|s| s.course_id))
                .chain(linked_courses.iter().copied()),
        );

        // 4. Quizzes, discussion topics, wiki pages, external tool tags, resource links.
        let quizzes = adb::quizzes_for_assignments(pool, &asg_ids).await?;
        let topic_asg_ids = uniq(
            asg_ids.iter().copied().chain(
                asgs.iter()
                    .filter(|a| a.submission_types.as_deref() == Some("discussion_topic"))
                    .filter_map(|a| a.parent_assignment_id),
            ),
        );
        let topics = adb::discussion_topics_for_assignments(pool, &topic_asg_ids).await?;
        let wiki_pages = adb::wiki_pages_for_assignments(pool, &asg_ids).await?;

        let quiz_ids: Vec<i64> = quizzes.iter().map(|q| q.id).collect();
        let topic_ids: Vec<i64> = topics.iter().map(|t| t.id).collect();
        let wp_ids: Vec<i64> = wiki_pages.iter().map(|(_, wp)| *wp).collect();

        for q in quizzes {
            if let Some(aid) = q.assignment_id {
                r.quizzes.entry(aid).or_insert(q);
            }
        }
        let mut topics_by_asg: HashMap<i64, adb::DiscussionTopic> = HashMap::new();
        for t in topics {
            if let Some(aid) = t.assignment_id {
                topics_by_asg.entry(aid).or_insert(t);
            }
        }
        for a in &asgs {
            if a.submission_types.as_deref() == Some("discussion_topic") {
                if let Some(pid) = a.parent_assignment_id {
                    if !topics_by_asg.contains_key(&a.id) {
                        if let Some(pt) = topics_by_asg.get(&pid).cloned() {
                            r.discussion_topics.entry(a.id).or_insert(pt);
                        }
                    }
                }
            }
        }
        for (aid, t) in topics_by_asg {
            r.discussion_topics.entry(aid).or_insert(t);
        }
        for (aid, wp_id) in wiki_pages {
            r.wiki_pages.entry(aid).or_insert(wp_id);
        }

        // External tool tags for assignments + duplicate_of targets (for original_lti_resource_link_id).
        let tag_target_ids = uniq(asg_ids.iter().copied().chain(dup_ids.iter().copied()));
        let ext_tags = adb::external_tool_tags(pool, &tag_target_ids).await?;
        let tool_ids = uniq(
            ext_tags
                .iter()
                .filter(|t| t.content_type.as_deref() == Some("ContextExternalTool"))
                .filter_map(|t| t.content_id),
        );
        r.quiz_lti_tool_ids = adb::external_tool_ids_quiz_lti(pool, &tool_ids)
            .await?
            .into_iter()
            .collect();
        for tag in ext_tags {
            r.external_tool_tags.insert(tag.context_id, tag);
        }
        for rl in adb::primary_resource_links(pool, &asg_ids).await? {
            r.resource_links.insert((rl.context_id, rl.resource_link_uuid.clone()), rl);
        }

        // 5. Context module tags + context modules.
        let mtags = adb::context_module_tags(pool, &asg_ids, &quiz_ids, &topic_ids, &wp_ids).await?;
        let mod_ids = uniq(mtags.iter().map(|t| t.context_module_id));
        for cm in adb::context_modules(pool, &mod_ids).await? {
            r.context_modules.insert(cm.id, cm);
        }
        for mt in mtags {
            r.module_tags
                .entry((mt.content_type.clone(), mt.content_id))
                .or_default()
                .push(mt);
        }

        // 6. Overrides + override students.
        let overrides = adb::overrides_for_assignments(pool, &asg_ids, &mod_ids).await?;
        let ov_ids: Vec<i64> = overrides.iter().map(|o| o.id).collect();
        for os in adb::override_students(pool, &ov_ids).await? {
            r.override_students
                .entry(os.assignment_override_id)
                .or_default()
                .push(os.user_id);
        }
        let ov_section_ids = uniq(
            overrides
                .iter()
                .filter(|o| o.set_type.as_deref() == Some("CourseSection"))
                .filter_map(|o| o.set_id),
        );
        let ov_group_ids = uniq(
            overrides
                .iter()
                .filter(|o| o.set_type.as_deref() == Some("Group"))
                .filter_map(|o| o.set_id)
                .chain(subs.iter().filter_map(|s| s.group_id)),
        );
        for g in adb::groups(pool, &ov_group_ids).await? {
            r.groups.insert(g.id, g);
        }
        r.overrides = overrides;

        // 7. Rubrics + learning outcomes.
        let ras = adb::rubric_associations(pool, &asg_ids).await?;
        let rubric_ids = uniq(ras.iter().map(|ra| ra.rubric_id));
        if !rubric_ids.is_empty() {
            for (id, guid) in adb::rubric_guids(pool, &rubric_ids).await? {
                r.rubric_guids.entry(id).or_default().push(guid);
            }
        }
        let rubrics = adb::rubrics(pool, &rubric_ids).await?;
        let mut outcome_ids = Vec::new();
        for rub in rubrics {
            let parsed = adb::parse_rubric_data(rub.data.as_deref());
            if let Ok(criteria) = &parsed {
                for c in criteria {
                    if let Some(oid) = c.learning_outcome_id {
                        outcome_ids.push(oid);
                    }
                }
            }
            r.parsed_rubrics.insert(rub.id, parsed);
            r.rubrics.insert(rub.id, rub);
        }
        for (oid, guid) in adb::learning_outcome_vendor_guids(pool, &uniq(outcome_ids)).await? {
            r.learning_outcome_guids.insert(oid, guid);
        }
        for ra in ras {
            r.rubric_associations.insert(ra.association_id, ra);
        }

        // 8. Counts, post policies, score statistics, course extras, plugins.
        for c in adb::assignment_counts(pool, &asg_ids).await? {
            r.counts.insert(c.assignment_id, c);
        }
        r.post_policies = adb::post_policies(pool, &course_ids, &asg_ids).await?;
        if need.include_score_statistics {
            for ss in adb::score_statistics(pool, &asg_ids).await? {
                r.score_statistics.insert(ss.assignment_id, ss);
            }
        }
        for ce in adb::course_extras(pool, &course_ids, now).await? {
            r.course_extras.insert(ce.id, ce);
        }
        for (cid, cnt) in adb::active_course_section_counts(pool, &course_ids).await? {
            r.active_section_counts.insert(cid, cnt);
        }
        r.active_plugins = adb::active_plugin_names(pool, &["assignment_freezer", "vericite"])
            .await?
            .into_iter()
            .collect();

        if r.course_extras.values().any(|course| course.horizon_course) {
            for duration in adb::assignment_durations(pool, &asg_ids).await? {
                r.durations.insert(duration.assignment_id, duration);
            }
        }
        if r.active_plugins.contains("assignment_freezer")
            && let Some(raw) = canvas_db::assignments_store::assignment_freezer_settings(pool).await?
        {
            r.freezer_attributes = [
                "title", "description", "lock_at", "points_possible", "grading_type", "submission_types",
                "assignment_group_id", "allowed_extensions", "group_category_id", "notify_of_update",
                "peer_reviews", "workflow_state",
            ].into_iter().filter(|attr| adb::freezer_attr_enabled(&raw, attr)).collect();
        }
        if r.active_plugins.contains("vericite") {
            r.vericite = canvas_db::outcomes_rubrics_rows::plugin_settings_by_name(pool, "vericite")
                .await?.and_then(|(settings, _)| settings);
        }

        // 9. Submission versions, originality reports, user category groups.
        for (sid, ver) in adb::submission_max_versions(pool, &sub_ids).await? {
            r.submission_versions.insert(sid, ver);
        }
        r.submissions_with_originality_reports = adb::submission_ids_with_originality_reports(pool, &sub_ids)
            .await?
            .into_iter()
            .collect();
        let qs_ids = uniq(subs.iter().filter_map(|s| s.quiz_submission_id));
        r.quiz_submission_version =
            canvas_db::submissions_rows::quiz_submission_finished_versions(pool, &qs_ids).await?;
        r.quiz_submissions_completed =
            canvas_db::submissions_rows::completed_quiz_submission_ids(pool, &qs_ids).await?.into_iter().collect();
        let tii_asg_ids = uniq(
            subs.iter()
                .filter(|s| s.turnitin_data.as_deref().is_some_and(|t| !t.trim().is_empty()))
                .map(|s| s.assignment_id),
        );
        r.assignments_with_tool_lookups =
            canvas_db::submissions_rows::assignment_ids_with_tool_lookups(pool, &tii_asg_ids)
                .await?
                .into_iter()
                .collect();
        let sub_user_ids = uniq(
            subs.iter()
                .map(|s| s.user_id)
                .chain(subs.iter().filter_map(|s| s.proxy_submitter_id)),
        );
        let group_cat_ids = uniq(asgs.iter().filter_map(|a| a.group_category_id));
        for (uid, gid, cat_id, name) in adb::user_groups_for_categories(pool, &sub_user_ids, &group_cat_ids).await? {
            r.user_category_groups.entry((uid, cat_id)).or_insert((gid, name));
        }

        // 10. Peer review submissions flag & viewer assessment requests.
        let pr_asgs: Vec<i64> = asgs.iter().filter(|a| a.peer_reviews).map(|a| a.id).collect();
        r.assignments_with_peer_review_subs = adb::assignments_with_peer_review_submissions(pool, &pr_asgs)
            .await?
            .into_iter()
            .collect();
        if let Some(v) = need.viewer {
            r.viewer_has_assigned_assessments = adb::user_has_assigned_assessments(pool, v).await?;
            if r.viewer_has_assigned_assessments && !asg_ids.is_empty() {
                for row in adb::viewer_assessment_requests(pool, v, &asg_ids).await? {
                    r.viewer_assessment_requests
                        .entry(row.assignment_id)
                        .or_default()
                        .push(row);
                }
            }
        }

        // 10b. Discussion rows for graded discussion topics (for `include_discussion_topic`).
        if !topic_ids.is_empty() {
            let dneed = DiscussionNeed {
                course: need.course,
                topics: topic_ids.clone(),
                viewer: need.viewer,
                include_assignment: false,
                ..DiscussionNeed::default()
            };
            let drows = Box::pin(DiscussionRows::load(pool, &dneed, domain_root, now)).await?;
            r.discussion_rows = Some(Box::new(drows));
        }

        // 10c. Closed grading periods per assignment / assignment_group.
        for &cid in &course_ids {
            let Some(ce) = r.course_extras.get(&cid) else {
                continue;
            };
            if !ce.has_closed_grading_periods {
                continue;
            }
            let c_asgs: Vec<i64> = asgs.iter().filter(|a| a.context_id == cid).map(|a| a.id).collect();
            if c_asgs.is_empty() {
                continue;
            }
            r.grading_periods.insert(cid, canvas_db::quizzes_store::course_grading_periods(pool, cid).await?);
            for aid in adb::assignments_in_closed_grading_period(pool, cid, &c_asgs, now).await? {
                r.in_closed_grading_period.insert(aid);
            }
            for aid in adb::assignment_group_in_closed_grading_period_ids(
                pool,
                cid,
                ce.enrollment_term_id,
                &c_asgs,
                now,
            )
            .await?
            {
                r.group_in_closed_grading_period.insert(aid);
            }
        }

        // 10d. Master course (blueprint) child & master restrictions.
        let mut child_mids: Vec<String> = Vec::new();
        for &cid in &course_ids {
            let Some(ce) = r.course_extras.get(&cid) else {
                continue;
            };
            if ce.is_child_course {
                for a in &asgs {
                    if a.context_id == cid {
                        if let Some(mid) = a.migration_id.as_deref() {
                            if mid.starts_with("mastercourse_") {
                                child_mids.push(mid.to_string());
                            }
                        }
                    }
                }
            }
            if ce.is_master_course {
                for (ct, obj_id, rest) in adb::master_course_template_restrictions(pool, cid).await? {
                    r.mc_master_restrictions.insert((cid, ct, obj_id), rest);
                }
            }
        }
        if !child_mids.is_empty() {
            child_mids.sort();
            child_mids.dedup();
            for (mid, rest) in adb::master_course_child_restrictions_by_mids(pool, &child_mids).await? {
                r.mc_child_restrictions.insert(mid, rest);
            }
        }

        // 10e. Observed students for viewer (used for observer differentiated assignment visibility).
        if let (Some(cid), Some(uid)) = (need.course.or_else(|| course_ids.first().copied()), need.viewer) {
            r.observed_students = adb::observed_student_ids(pool, cid, uid).await?;
        }

        // 11. Assignment visibility student list.
        if need.include_visibility {
            for &cid in &course_ids {
                let students = adb::course_student_ids(pool, cid).await?;
                let ids: Vec<_> = asgs
                    .iter()
                    .filter(|a| a.context_id == cid && !r.assignment_visible_to_everyone(a))
                    .map(|a| a.id)
                    .collect();
                for (aid, uid) in canvas_db::modules_rows::assignment_student_pairs(pool, cid, &students, &ids).await? {
                    r.visible_students.entry(aid).or_default().push(uid);
                }
                r.course_students.insert(cid, students);
            }
        }

        // 12. Profile picture attachments for avatars.
        let avatar_users = uniq(need.include_avatars_for_users.iter().copied());
        for pic in adb::user_profile_pic_attachments(pool, &avatar_users).await? {
            r.profile_pics.entry(pic.context_id).or_default().push(pic);
        }

        // 13. Needs grading counts (for full/limited visibility; section-limited recomputed below if needed).
        if need.include_needs_grading || need.include_needs_grading_by_section {
            for &cid in &course_ids {
                let c_asgs: Vec<i64> = asgs.iter().filter(|a| a.context_id == cid).map(|a| a.id).collect();
                if c_asgs.is_empty() {
                    continue;
                }
                let vis_secs = match need.viewer {
                    Some(me) => {
                        let mut vis = db::visibilities(pool, cid, me).await?;
                        vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
                        let limited = !vis.is_empty() && vis.iter().all(|v| v.1);
                        if limited {
                            Some(vis.into_iter().map(|v| v.0).collect::<Vec<_>>())
                        } else {
                            None
                        }
                    }
                    None => None,
                };
                // `r.assignments` is filled at the end of `load`, so read `asgs`.
                let (mod_unpub_asgs, non_mod_asgs): (Vec<i64>, Vec<i64>) = c_asgs
                    .iter()
                    .copied()
                    .partition(|id| {
                        asgs.iter()
                            .any(|a| a.id == *id && a.moderated_grading && a.grades_published_at.is_none())
                    });
                let (sub_asgs, normal_asgs): (Vec<i64>, Vec<i64>) = non_mod_asgs
                    .iter()
                    .copied()
                    .partition(|id| asgs.iter().any(|a| a.id == *id && a.has_sub_assignments));
                if need.include_needs_grading {
                    for (aid, cnt) in adb::needs_grading_counts(pool, cid, &normal_asgs, vis_secs.as_deref()).await? {
                        r.needs_grading_counts.insert(aid, cnt);
                    }
                    for (aid, cnt) in
                        adb::needs_grading_counts_for_sub_assignments(pool, cid, &sub_asgs, vis_secs.as_deref()).await?
                    {
                        r.needs_grading_counts.insert(aid, cnt);
                    }
                    if let Some(me) = need.viewer {
                        for (aid, cnt) in adb::needs_moderated_grading_counts(
                            pool,
                            cid,
                            &mod_unpub_asgs,
                            me,
                            vis_secs.as_deref(),
                        )
                        .await?
                        {
                            r.needs_grading_counts.insert(aid, cnt);
                        }
                    }
                }
                if need.include_needs_grading_by_section {
                    let (sec_sub_asgs, sec_normal_asgs): (Vec<i64>, Vec<i64>) = c_asgs
                        .iter()
                        .copied()
                        .partition(|id| asgs.iter().any(|a| a.id == *id && a.has_sub_assignments));
                    for (aid, sid, cnt) in
                        adb::needs_grading_counts_by_section(pool, cid, &sec_normal_asgs, vis_secs.as_deref()).await?
                    {
                        r.needs_grading_by_section.entry(aid).or_default().push((sid, cnt));
                    }
                    for (aid, sid, cnt) in adb::needs_grading_counts_by_section_for_sub_assignments(
                        pool,
                        cid,
                        &sec_sub_asgs,
                        vis_secs.as_deref(),
                    )
                    .await?
                    {
                        r.needs_grading_by_section.entry(aid).or_default().push((sid, cnt));
                    }
                }
            }
        }

        // 14. Load base `Rows` (users, courses, accounts, sections).
        let all_users = uniq(
            need.users
                .iter()
                .copied()
                .chain(sub_user_ids)
                .chain(avatar_users)
                .chain(need.viewer),
        );
        let base_need = Need {
            course: need.course.or_else(|| course_ids.first().copied()),
            users: all_users,
            sections: ov_section_ids,
            course_json: course_ids.clone(),
            viewer: need.viewer,
            ..Need::default()
        };
        r.base = Rows::load(pool, &base_need, domain_root).await?;
        // AbstractAssignment#grading_standard_or_default prefers the assignment
        // standard to the course and account standards already loaded by Rows.
        let extra = uniq(asgs.iter().filter_map(|a| a.grading_standard_id)
            .filter(|id| *id > 0 && !r.base.grading_standards.contains_key(id)));
        if !extra.is_empty() {
            use canvas_db::grading_config_rows::{Scope, standards};
            for standard in standards(pool, &Scope::Ids(extra)).await? {
                r.base.grading_standards.insert(standard.id, standard);
            }
        }
        let acct_ids: Vec<i64> = r.base.accounts.keys().copied().collect();
        r.has_brand_overrides = adb::accounts_have_brand_overrides(pool, &acct_ids).await?;
        for trow in adb::accounts_turnitin_info(pool, &acct_ids).await? {
            r.account_turnitin.insert(trow.id, trow);
        }

        // Resolve course-level `peer_review_allocation_and_grading` flag (state: hidden, applies_to: Course).
        if !course_ids.is_empty() {
            let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
            let flag_accts = uniq(acct_ids.iter().copied().chain(site_admin));
            let flag_rows = adb::feature_flag_states(
                pool,
                "peer_review_allocation_and_grading",
                &course_ids,
                &flag_accts,
            )
            .await?;
            let mut acct_flags: HashMap<i64, String> = HashMap::new();
            let mut course_flags: HashMap<i64, String> = HashMap::new();
            for (ct, cid, st) in flag_rows {
                if ct == "Account" {
                    acct_flags.insert(cid, st);
                } else if ct == "Course" {
                    course_flags.insert(cid, st);
                }
            }
            for &cid in &course_ids {
                let Some(course_row) = r.base.courses.get(&cid) else {
                    continue;
                };
                // Walk from highest ancestor (site_admin -> root -> ... -> course account) down to course.
                let mut chain: Vec<i64> = Vec::new();
                let mut cur = Some(course_row.row.account_id);
                while let Some(aid) = cur {
                    if chain.contains(&aid) {
                        break;
                    }
                    chain.push(aid);
                    cur = r.base.accounts.get(&aid).and_then(|a| a.row.parent_account_id);
                }
                if let Some(sa) = site_admin {
                    if !chain.contains(&sa) {
                        chain.push(sa);
                    }
                }
                chain.reverse();
                let mut found: Option<&str> = None;
                let mut locked = false;
                for aid in chain {
                    if let Some(st) = acct_flags.get(&aid) {
                        found = Some(st.as_str());
                        if st != "allowed" && st != "allowed_on" {
                            locked = true;
                            break;
                        }
                    }
                }
                if !locked {
                    if let Some(st) = course_flags.get(&cid) {
                        found = Some(st.as_str());
                    }
                }
                if matches!(found, Some("on" | "allowed_on")) {
                    r.course_peer_review_enabled.insert(cid);
                }
            }
        }

        for a in asgs {
            r.assignments.insert(a.id, a);
        }
        for g in ags {
            r.assignment_groups.insert(g.id, g);
        }
        for s in subs {
            r.submissions.insert(s.id, s);
        }
        Ok(r)
    }

    /// The files scope of the graded topics loaded for `include_discussion_topic`
    /// (their attachments), for callers that load files facts.
    pub fn discussion_files_scope(&self, viewer: Option<i64>, domain_root: i64) -> Option<FilesScope> {
        self.discussion_rows.as_ref().map(|d| d.policy_scopes(viewer, domain_root).2)
    }

    /// What `load_groups` + `coursework_facts::load` must load for these rows and `viewer`.
    pub fn policy_scopes(&self, viewer: Option<i64>, domain_root: i64) -> (GroupScope, CourseworkScope) {
        let mut gscope = self.base.policy_scope(viewer, domain_root);
        let extra_users: Vec<UserId> = self
            .course_students
            .values()
            .flatten()
            .copied()
            .chain(self.observed_students.iter().copied())
            .map(UserId)
            .collect();
        gscope.users.extend(extra_users);
        gscope.groups = self.groups.keys().copied().collect();
        let mut cw = CourseworkScope {
            assignments: self.assignments.keys().copied().collect(),
            submissions: self.submissions.keys().copied().collect(),
            discussion_topics: self.discussion_topics.values().map(|t| t.id).collect(),
            discussion_entries: vec![],
        };
        if let Some(drows) = &self.discussion_rows {
            let (dg, dcw, _df) = drows.policy_scopes(viewer, domain_root);
            let mut users: BTreeSet<i64> = gscope.users.iter().map(|u| u.0).collect();
            users.extend(dg.users.iter().map(|u| u.0));
            gscope.users = users.into_iter().map(UserId).collect();

            let mut courses: BTreeSet<i64> = gscope.courses.iter().map(|c| c.0).collect();
            courses.extend(dg.courses.iter().map(|c| c.0));
            gscope.courses = courses.into_iter().map(CourseId).collect();

            let mut accounts: BTreeSet<i64> = gscope.accounts.iter().map(|a| a.0).collect();
            accounts.extend(dg.accounts.iter().map(|a| a.0));
            gscope.accounts = accounts.into_iter().map(AccountId).collect();

            let mut groups: BTreeSet<i64> = gscope.groups.into_iter().collect();
            groups.extend(dg.groups);
            gscope.groups = groups.into_iter().collect();

            let mut sections: BTreeSet<i64> = gscope.course_sections.into_iter().collect();
            sections.extend(dg.course_sections);
            gscope.course_sections = sections.into_iter().collect();

            let mut cw_asgs: BTreeSet<i64> = cw.assignments.into_iter().collect();
            cw_asgs.extend(dcw.assignments);
            cw.assignments = cw_asgs.into_iter().collect();

            let mut cw_topics: BTreeSet<i64> = cw.discussion_topics.into_iter().collect();
            cw_topics.extend(dcw.discussion_topics);
            cw.discussion_topics = cw_topics.into_iter().collect();
        }
        (gscope, cw)
    }
}

/// Request context for the assignment/submission/group/avatar/locked_for serializers.
pub struct AssignmentView<'a> {
    pub view: &'a View<'a>,
    pub rows: &'a AssignmentRows,
    pub encryption_key: &'a str,
    pub jwt_key: Option<&'a str>,
}

#[derive(Clone, Debug)]
pub struct AssignmentArgs<'a> {
    pub assignment: i64,
    pub include_discussion_topic: bool,
    pub include_all_dates: bool,
    pub override_dates: bool,
    pub needs_grading_count_by_section: bool,
    pub exclude_response_fields: &'a [String],
    pub include_can_edit: bool,
    pub webhook_info: Option<&'a Value>,
    pub include_assessment_requests: bool,
    pub include_peer_review: bool,
    pub include_grades_published: bool,
    pub include_module_ids: bool,
    pub include_visibility: bool,
    pub include_score_statistics: bool,
    pub include_overrides: bool,
    pub include_checkpoints: bool,
    pub include_has_rubric: bool,
    pub include_can_submit: bool,
    pub include_ab_guid: bool,
    pub empty_visibility_when_everyone: bool,
    /// When `true` (matching `AssignmentVisibilityService` in `assignments_api#index`),
    /// unpublished assignments return `assignment_visibility: []`.
    /// When `false` (matching `Assignment#students_with_visibility` in `show`/`assignment_groups`),
    /// unpublished assignments still check student visibility via overrides.
    pub visibility_requires_published: bool,
    pub bucket: Option<&'a str>,
    /// Single submission id or array of submission ids (observed_users).
    pub submission: Option<AssignmentSubmission<'a>>,
    pub submission_includes: &'a [String],
    pub master_course_status: Option<MasterCourseStatus>,
}

#[derive(Clone, Copy, Debug)]
pub enum AssignmentSubmission<'a> {
    One(i64),
    Many(&'a [i64]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MasterCourseStatus {
    Master,
    Child,
}

impl Default for AssignmentArgs<'_> {
    fn default() -> Self {
        Self {
            assignment: 0,
            include_discussion_topic: true,
            include_all_dates: false,
            override_dates: true,
            needs_grading_count_by_section: false,
            exclude_response_fields: &[],
            include_can_edit: false,
            webhook_info: None,
            include_assessment_requests: false,
            include_peer_review: false,
            include_grades_published: false,
            include_module_ids: false,
            include_visibility: false,
            include_score_statistics: false,
            include_overrides: false,
            include_checkpoints: false,
            include_has_rubric: false,
            include_can_submit: false,
            include_ab_guid: false,
            empty_visibility_when_everyone: false,
            visibility_requires_published: false,
            bucket: None,
            submission: None,
            submission_includes: &[],
            master_course_status: None,
        }
    }
}

fn has(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

/// Safe subset of `Api#api_user_content`: returns `None`/blank unchanged, and
/// returns plain text or a simple `<p>...</p>` with no entities/links/tags unchanged
/// when no brand mobile overrides are configured. The caller pre-renders other HTML.
pub(crate) fn api_user_content(html: Option<&str>, has_brand_overrides: bool) -> Result<Option<String>, ProjectionError> {
    let Some(s) = html else {
        return Ok(None);
    };
    if s.trim().is_empty() {
        return Ok(Some(s.to_string()));
    }
    if has_brand_overrides {
        return Err(ProjectionError::Missing("api_user_content with brand overrides"));
    }
    if is_plain_text_safe(s) {
        return Ok(Some(s.to_string()));
    }
    if let Some(inner) = s.strip_prefix("<p>").and_then(|x| x.strip_suffix("</p>")) {
        if is_plain_text_safe(inner) {
            return Ok(Some(s.to_string()));
        }
    }
    Err(ProjectionError::Missing("api_user_content"))
}

fn is_plain_text_safe(s: &str) -> bool {
    !s.contains(['<', '>', '&', '\r', '\0'])
}

impl AssignmentView<'_> {
    pub(crate) fn assignment_row(&self, id: i64) -> &adb::Assignment {
        self.rows
            .assignments
            .get(&id)
            .unwrap_or_else(|| panic!("assignment {id} not loaded"))
    }

    pub(crate) fn submission_row(&self, id: i64) -> &adb::Submission {
        self.rows
            .submissions
            .get(&id)
            .unwrap_or_else(|| panic!("submission {id} not loaded"))
    }

    pub(crate) fn course_account_id(&self, course_id: i64) -> i64 {
        self.view.rows.courses[&course_id].row.account_id
    }

    pub(crate) fn course_root_account_id(&self, course_id: i64) -> i64 {
        self.view.rows.courses[&course_id].row.root_account_id
    }

    pub(crate) fn course_settings(&self, course_id: i64) -> &Settings {
        &self.view.rows.courses[&course_id].settings
    }

    pub(crate) fn course_discussion_checkpoints_enabled(&self, course_id: i64) -> bool {
        self.view
            .p
            .feature_enabled(AccountId(self.course_account_id(course_id)), "discussion_checkpoints")
    }

    pub(crate) fn course_peer_review_allocation_enabled(&self, course_id: i64) -> bool {
        self.rows.course_peer_review_enabled.contains(&course_id)
    }

    pub(crate) fn course_enable_paces(&self, course_id: i64) -> bool {
        self.course_settings(course_id).truthy("enable_course_paces")
    }

    pub(crate) fn course_account_membership_allows(&self, course_id: i64) -> bool {
        let Some(me) = self.view.viewer else {
            return false;
        };
        let c = &self.view.p.facts.courses[&CourseId(course_id)];
        let chain = self.view.p.chain_with_site_admin(c.account);
        self.view
            .p
            .facts
            .account_users
            .iter()
            .any(|au| au.active && au.user == UserId(me) && chain.contains(&au.account))
    }

    pub(crate) fn assignment_is_quiz(&self, a: &adb::Assignment) -> bool {
        a.submission_types.as_deref() == Some("online_quiz") && self.rows.quizzes.contains_key(&a.id)
    }

    pub(crate) fn assignment_is_discussion_topic(&self, a: &adb::Assignment) -> bool {
        a.submission_types.as_deref() == Some("discussion_topic") && self.rows.discussion_topics.contains_key(&a.id)
    }

    pub(crate) fn assignment_is_quiz_lti(&self, a: &adb::Assignment) -> bool {
        a.submission_types.as_deref() == Some("external_tool")
            && self.rows.external_tool_tags.get(&a.id).is_some_and(|tag| {
                tag.content_type.as_deref() == Some("ContextExternalTool")
                    && tag.content_id.is_some_and(|tid| self.rows.quiz_lti_tool_ids.contains(&tid))
            })
    }

    pub(crate) fn assignment_post_manually(&self, a: &adb::Assignment) -> bool {
        if let Some(pp) = self.rows.post_policies.iter().find(|p| p.assignment_id == Some(a.id)) {
            return pp.post_manually;
        }
        self.rows
            .post_policies
            .iter()
            .find(|p| p.assignment_id.is_none() && p.course_id == Some(a.context_id))
            .is_some_and(|p| p.post_manually)
    }

    pub(crate) fn assignment_anonymize_students(&self, a: &adb::Assignment) -> bool {
        if a.anonymous_grading != Some(true) {
            return false;
        }
        if a.moderated_grading {
            return a.grades_published_at.is_none();
        }
        self.rows.counts.get(&a.id).is_some_and(|c| c.has_unposted_anonymous)
    }

    /// `Api::V1::Assignment#assignment_json`.
    pub fn assignment_json(&self, args: &AssignmentArgs) -> Json {
        self.assignment_json_for(self.assignment_row(args.assignment), args)
    }

    /// Serialize the row supplied by the caller. The calendar can pass
    /// multiple copies of the same assignment with different dates, and
    /// sets override_dates to false to keep the dates on each copy.
    pub fn assignment_json_for(&self, a: &adb::Assignment, args: &AssignmentArgs) -> Json {
        let course_id = a.context_id;
        let now = self.view.p.now();

        // `lock_explanation` prints in `Time.zone`, which a caller without
        // `locked_for::in_zone` hasn't given; refuse the zones UTC would get wrong.
        let non_utc_tz = !crate::locked_for::zone_given() && self
            .rows
            .course_extras
            .get(&course_id)
            .and_then(|c| c.time_zone.as_deref())
            .is_some_and(|z| z != "UTC" && z != "Etc/UTC");

        // Compute overridden dates for viewer.
        let (eff_unlock, eff_lock, eff_due) = if args.override_dates {
            self.overridden_dates_for(a, self.view.viewer)
        } else {
            (a.unlock_at, a.lock_at, a.due_at)
        };

        // Compute lock_info (needed both for `filter_attributes_for_user` and `locked_json`).
        let lock_info = self.assignment_lock_info(a)?;
        if lock_info.is_some() && non_utc_tz {
            return Err(ProjectionError::Missing("lock_explanation with non-UTC course timezone"));
        }
        let include_desc = match (&lock_info, self.view.viewer) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(li), Some(_)) => li.can_view_description(),
        };
        let exclude_desc = has(args.exclude_response_fields, "description");

        let mut hash = Map::new();
        hash.insert("id".into(), a.id.into());
        hash.insert("description".into(), opt(a.description.clone()));
        if exclude_desc {
            hash.shift_remove("description");
        }
        // Re-insert in exact `API_ALLOWED_ASSIGNMENT_OUTPUT_FIELDS` order:
        hash.clear();
        hash.insert("id".into(), a.id.into());
        hash.insert("position".into(), opt(a.position));
        if !exclude_desc && include_desc {
            hash.insert("description".into(), opt(a.description.clone()));
        }
        hash.insert("points_possible".into(), opt(a.points_possible));
        hash.insert("grading_type".into(), opt(a.grading_type.clone()));
        hash.insert("created_at".into(), time(a.created_at));
        hash.insert("updated_at".into(), time(a.updated_at));
        hash.insert("due_at".into(), time(eff_due));
        hash.insert("final_grader_id".into(), opt(a.final_grader_id));
        hash.insert("grader_count".into(), opt(a.grader_count));
        hash.insert("graders_anonymous_to_graders".into(), opt(a.graders_anonymous_to_graders));
        hash.insert("grader_comments_visible_to_graders".into(), opt(a.grader_comments_visible_to_graders));
        hash.insert("grader_names_visible_to_final_grader".into(), opt(a.grader_names_visible_to_final_grader));
        hash.insert("lock_at".into(), time(eff_lock));
        hash.insert("unlock_at".into(), time(eff_unlock));
        hash.insert("assignment_group_id".into(), opt(a.assignment_group_id));
        hash.insert("peer_reviews".into(), a.peer_reviews.into());
        hash.insert("anonymous_peer_reviews".into(), a.anonymous_peer_reviews.into());
        hash.insert("automatic_peer_reviews".into(), a.automatic_peer_reviews.into());
        hash.insert("intra_group_peer_reviews".into(), a.intra_group_peer_reviews.into());
        hash.insert("post_to_sis".into(), a.post_to_sis.into());
        hash.insert("grade_group_students_individually".into(), a.grade_group_students_individually.into());
        hash.insert("group_category_id".into(), opt(a.group_category_id));
        hash.insert("grading_standard_id".into(), opt(a.grading_standard_id));
        hash.insert("moderated_grading".into(), a.moderated_grading.into());
        hash.insert("hide_in_gradebook".into(), a.hide_in_gradebook.into());
        hash.insert("omit_from_final_grade".into(), a.omit_from_final_grade.into());
        hash.insert("suppress_assignment".into(), a.suppress_assignment.into());
        hash.insert("anonymous_instructor_annotations".into(), a.anonymous_instructor_annotations.into());
        hash.insert("anonymous_grading".into(), opt(a.anonymous_grading));
        hash.insert("allowed_attempts".into(), opt(a.allowed_attempts));
        hash.insert("annotatable_attachment_id".into(), opt(a.annotatable_attachment_id));

        // `filter_attributes_for_user` inserts `"lock_info"` here when locked!
        if let Some(li) = &lock_info {
            hash.insert("lock_info".into(), Value::Object(li.to_json()));
        }

        // `description = api_user_content(hash["description"], ...)`
        let raw_desc_for_api = hash.get("description").and_then(|v| v.as_str()).map(str::to_string);
        let description = match crate::pre_rendered(
            &self.rows.base.user_content,
            &format!("assignment_{}", a.id),
            raw_desc_for_api.as_deref(),
        ) {
            Some(r) => r?,
            None => api_user_content(raw_desc_for_api.as_deref(), self.rows.has_brand_overrides)?,
        };

        // `secure_params` & `lti_context_id`
        let lti_cid_for_jwt = a
            .lti_context_id
            .clone()
            .unwrap_or_else(random_uuid_v4);
        let include_lti_desc = description.as_deref().is_some_and(|d| !d.trim().is_empty());
        hash.insert(
            "secure_params".into(),
            Value::String(self.secure_params_jwt(&lti_cid_for_jwt, a.description.as_deref(), include_lti_desc)?),
        );
        hash.insert("lti_context_id".into(), opt(a.lti_context_id.clone()));
        hash.insert("course_id".into(), course_id.into());
        hash.insert("name".into(), opt(a.title.clone()));
        hash.insert("suppress_assignment".into(), a.suppress_assignment.into());
        let st_arr: Vec<Value> = match a.submission_types.as_deref() {
            Some(s) if !s.is_empty() => s.split(',').map(|x| Value::String(x.to_string())).collect(),
            _ => vec![],
        };
        hash.insert("submission_types".into(), Value::Array(st_arr));

        let counts = self.rows.counts.get(&a.id);
        hash.insert(
            "has_submitted_submissions".into(),
            counts.is_some_and(|c| c.submitted_count > 0).into(),
        );
        let (due_date_req, max_name_len) = self.sis_assignment_requirements(a)?;
        hash.insert("due_date_required".into(), due_date_req.into());
        hash.insert("max_name_length".into(), max_name_len.into());
        if a.allowed_attempts.is_none() {
            hash.insert("allowed_attempts".into(), (-1).into());
        }
        let paced = self.course_enable_paces(course_id);
        if paced {
            hash.insert("in_paced_course".into(), true.into());
        }
        if !has(args.exclude_response_fields, "in_closed_grading_period") {
            let in_closed = self.assignment_in_closed_grading_period(a)?;
            hash.insert("in_closed_grading_period".into(), in_closed.into());
        }
        if let Some(avail) = availability_status(eff_unlock, eff_lock, now) {
            hash.insert("availability_status".into(), avail);
        }
        if args.include_grades_published {
            let gp = !a.moderated_grading || a.grades_published_at.is_some();
            hash.insert("grades_published".into(), gp.into());
        }
        let graded = a.grading_type.as_deref() != Some("not_graded");
        let graded_subs_exist = graded
            && counts.is_some_and(|c| c.graded_count > 0 || c.has_provisional_grades);
        hash.insert("graded_submissions_exist".into(), graded_subs_exist.into());

        if args.include_checkpoints && self.course_discussion_checkpoints_enabled(course_id) {
            hash.insert("has_sub_assignments".into(), a.has_sub_assignments.into());
            let sub_ids = self
                .rows
                .sub_assignments
                .get(&a.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut checkpoints = Vec::with_capacity(sub_ids.len());
            for &sid in sub_ids {
                let sub = self.assignment_row(sid);
                let can_update = self
                    .view
                    .p
                    .facts
                    .coursework
                    .assignments
                    .get(&sid)
                    .is_some_and(|sa| self.view.p.grants(sa, self.view.viewer.map(UserId), "update"));
                let ovs = if can_update {
                    let active_ovs: Vec<&adb::AssignmentOverride> = self
                        .rows
                        .overrides
                        .iter()
                        .filter(|o| o.assignment_id == Some(sid) && o.workflow_state == "active")
                        .collect();
                    self.assignment_overrides_json(&active_ovs)?
                } else {
                    vec![]
                };
                // `sub_assignment.overridden_for(user)` under override_dates
                let (unlock_at, lock_at, due_at) = if args.override_dates {
                    self.overridden_dates_for(sub, self.view.viewer)
                } else {
                    (sub.unlock_at, sub.lock_at, sub.due_at)
                };
                let mut cp = Map::new();
                cp.insert("name".into(), opt(sub.title.clone()));
                cp.insert("tag".into(), opt(sub.sub_assignment_tag.clone()));
                cp.insert("points_possible".into(), opt(sub.points_possible));
                cp.insert("due_at".into(), time(due_at));
                cp.insert("only_visible_to_overrides".into(), sub.only_visible_to_overrides.into());
                cp.insert("overrides".into(), Value::Array(ovs));
                cp.insert("unlock_at".into(), time(unlock_at));
                cp.insert("lock_at".into(), time(lock_at));
                checkpoints.push(Value::Object(cp));
            }
            hash.insert("checkpoints".into(), Value::Array(checkpoints));
        }
        if a.kind == "SubAssignment" {
            hash.insert("sub_assignment_tag".into(), opt(a.sub_assignment_tag.clone()));
        }

        if args.include_overrides {
            let active_ovs: Vec<&adb::AssignmentOverride> = self
                .rows
                .association_overrides
                .as_ref()
                .unwrap_or(&self.rows.overrides)
                .iter()
                .filter(|o| o.assignment_id == Some(a.id) && o.workflow_state == "active")
                .collect();
            let list = self.assignment_overrides_json(&active_ovs)?;
            hash.insert("overrides".into(), Value::Array(list));
        }

        hash.insert("omit_from_final_grade".into(), a.omit_from_final_grade.into());
        hash.insert("hide_in_gradebook".into(), a.hide_in_gradebook.into());

        let acct_id = self.course_account_id(course_id);
        if account_chain_turnitin_enabled(&self.rows.account_turnitin, acct_id) {
            let default_orig =
                account_chain_closest_turnitin_originality(&self.rows.account_turnitin, acct_id);
            let ts = build_turnitin_settings_json(a.turnitin_settings.as_deref(), &default_orig)?;
            hash.insert("turnitin_enabled".into(), a.turnitin_enabled.into());
            hash.insert("turnitin_settings".into(), Value::Object(ts));
        }

        if self.rows.active_plugins.contains("vericite") {
            hash.insert("vericite_enabled".into(), a.vericite_enabled.into());
            hash.insert("vericite_settings".into(), vericite_settings_json(a.turnitin_settings.as_deref(), self.rows.vericite.as_deref())?);
        }

        if self.rows.active_plugins.contains("assignment_freezer") {
            let frozen = a.freeze_on_copy && a.copied
                && (self.view.viewer.is_none() || !self.view.course_can(course_id, "manage_frozen_assignments"));
            hash.insert("freeze_on_copy".into(), a.freeze_on_copy.into());
            hash.insert("frozen".into(), (self.view.viewer.is_none() || frozen).into());
            hash.insert("frozen_attributes".into(), if frozen { json!(self.rows.freezer_attributes) } else { json!([]) });
        }

        let quiz = self.rows.quizzes.get(&a.id).filter(|_| a.submission_types.as_deref() == Some("online_quiz"));
        let is_quiz_asg = quiz.is_some_and(|q| q.quiz_type.as_deref() == Some("assignment"));
        hash.insert("is_quiz_assignment".into(), is_quiz_asg.into());

        let is_quiz_lti = self.assignment_is_quiz_lti(a);
        let ext_tag = self.rows.external_tool_tags.get(&a.id);
        let can_dup = quiz.is_none()
            && !(ext_tag.is_some()
                && a.submission_types.as_deref().is_some_and(|s| s.contains("external_tool"))
                && !is_quiz_lti);
        hash.insert("can_duplicate".into(), can_dup.into());

        let dup = a.duplicate_of_id.and_then(|id| self.rows.duplicate_of.get(&id));
        hash.insert("original_course_id".into(), opt(dup.map(|d| d.context_id)));
        hash.insert("original_assignment_id".into(), opt(dup.map(|d| d.id)));
        let orig_rl_id = dup.and_then(|d| self.lti_resource_link_id(d.id));
        hash.insert("original_lti_resource_link_id".into(), opt(orig_rl_id));
        hash.insert("original_assignment_name".into(), opt(dup.and_then(|d| d.title.clone())));
        hash.insert("original_quiz_id".into(), opt(a.migrate_from_id));
        hash.insert("workflow_state".into(), a.workflow_state.clone().into());
        hash.insert("important_dates".into(), a.important_dates.into());

        if is_quiz_lti {
            hash.insert("is_quiz_lti_assignment".into(), true.into());
            hash.insert("frozen_attributes".into(), json!(["submission_types"]));
            let settings_val = match a.settings.as_deref() {
                Some(raw) => serde_json::from_str::<Value>(raw).unwrap_or(Value::Null),
                None => Value::Null,
            };
            hash.insert("settings".into(), settings_val);
        }

        if a.submission_types.as_deref() == Some("external_tool") && ext_tag.is_some() {
            let tag = ext_tag.unwrap();
            let mut m = Map::new();
            m.insert("url".into(), opt(tag.url.clone()));
            hash.insert("external_tool_tag_attributes".into(), Value::Object(m));
        }

        if !exclude_desc {
            hash.insert("description".into(), opt(description));
        }

        let can_manage = self.view.course_can(course_id, "manage")
            || self.view.course_can(course_id, "manage_grades")
            || self.view.course_can(course_id, "manage_assignments_edit");
        hash.insert("muted".into(), a.muted.into());

        let url_asg_id = if a.kind == "PeerReviewSubAssignment" {
            a.parent_assignment_id.unwrap_or(a.id)
        } else {
            a.id
        };
        let asg_param = canvas_core::id::GlobalId(url_asg_id).to_param();
        let course_param = canvas_core::id::GlobalId(course_id).to_param();
        hash.insert(
            "html_url".into(),
            Value::String(format!("{}/courses/{course_id}/assignments/{asg_param}", self.view.origin)),
        );

        if self.can_view_speed_grader(course_id) {
            hash.insert(
                "speed_grader_url".into(),
                Value::String(format!(
                    "{}/courses/{course_param}/gradebook/speed_grader?assignment_id={}",
                    self.view.origin, a.id
                )),
            );
        }
        if can_manage {
            hash.insert("has_overrides".into(), self.rows.assignment_has_overrides(a).into());
        }

        if a.submission_types.as_deref() == Some("external_tool") {
            if let Some(tag) = ext_tag {
                let mut tool = Map::new();
                tool.insert("url".into(), opt(tag.url.clone()));
                tool.insert("new_tab".into(), opt(tag.new_tab));
                let ext_data = match tag.external_data.as_deref() {
                    Some(raw) => serde_json::from_str::<Value>(raw).unwrap_or(Value::Null),
                    None => Value::Null,
                };
                tool.insert("external_data".into(), ext_data);
                tool.insert("resource_link_id".into(), opt(self.lti_resource_link_id(a.id)));
                let rl = a
                    .lti_context_id
                    .as_deref()
                    .and_then(|cid| self.rows.resource_links.get(&(a.id, cid.to_string())));
                tool.insert("resource_link_title".into(), opt(rl.and_then(|x| x.title.clone())));
                if let Some(cid) = tag.content_id {
                    tool.insert("content_type".into(), opt(tag.content_type.clone()));
                    // the stored value: shard-local for a tool on the tag's shard
                    let same = canvas_core::id::GlobalId(cid).shard() == canvas_core::id::GlobalId(tag.id).shard();
                    let cid = if same { canvas_core::id::GlobalId(cid).local() } else { cid };
                    tool.insert("content_id".into(), cid.into());
                }
                let custom = rl
                    .and_then(|x| x.custom.as_deref())
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .unwrap_or(Value::Null);
                tool.insert("custom_params".into(), custom);
                hash.insert("external_tool_tag_attributes".into(), Value::Object(tool));
                hash.insert(
                    "url".into(),
                    Value::String(assessment_launch_url(self.view.origin, course_id, a.id)),
                );
            }
        }

        if let Some(info) = args.webhook_info {
            hash.insert("webhook_info".into(), info.clone());
        }

        // `extract_peer_review_params`
        if a.peer_reviews {
            let pr_alloc = self.course_peer_review_allocation_enabled(course_id);
            if a.automatic_peer_reviews || pr_alloc {
                hash.insert("peer_review_count".into(), opt(a.peer_review_count));
                if a.automatic_peer_reviews {
                    hash.insert("peer_reviews_assign_at".into(), time(a.peer_reviews_due_at));
                    hash.insert("intra_group_peer_reviews".into(), a.intra_group_peer_reviews.into());
                } else if pr_alloc {
                    hash.insert("peer_review_submission_required".into(), a.peer_review_submission_required.into());
                    hash.insert("peer_review_across_sections".into(), a.peer_review_across_sections.into());
                }
                if pr_alloc {
                    let has_prs = a.kind == "Assignment" && self.rows.assignments_with_peer_review_subs.contains(&a.id);
                    hash.insert("has_peer_review_submissions".into(), has_prs.into());
                }
            }
        }

        // `needs_grading_count` & `needs_grading_count_by_section`
        if !has(args.exclude_response_fields, "needs_grading_count") && self.view.course_can(course_id, "manage_grades") {
            if args.needs_grading_count_by_section {
                let secs: Vec<Value> = self
                    .rows
                    .needs_grading_by_section
                    .get(&a.id)
                    .into_iter()
                    .flatten()
                    .map(|(sid, cnt)| json!({ "section_id": sid, "needs_grading_count": cnt }))
                    .collect();
                hash.insert("needs_grading_count_by_section".into(), Value::Array(secs));
            }
            let cnt = self.rows.needs_grading_counts.get(&a.id).copied().unwrap_or(0);
            hash.insert("needs_grading_count".into(), cnt.into());
        }

        // SIS fields
        if self.view.course_can(course_id, "read_sis") || self.view.course_can(course_id, "manage_sis") {
            hash.insert("sis_assignment_id".into(), opt(a.sis_source_id.clone()));
            hash.insert("integration_id".into(), opt(a.integration_id.clone()));
            let int_data = yaml_hash_to_json_value(a.integration_data.as_deref())?;
            hash.insert("integration_data".into(), int_data);
        }

        // Quiz fields
        if let Some(q) = quiz {
            hash.insert("quiz_id".into(), q.id.into());
            hash.insert("anonymous_submissions".into(), q.anonymous_submissions.into());
        }

        // Allowed extensions
        match crate::stored_json(a.allowed_extensions.as_deref())? {
            Value::Null => {}
            Value::Array(exts) => {
                if !exts.is_empty() {
                    hash.insert("allowed_extensions".into(), Value::Array(exts));
                }
            }
            _ => return Err(ProjectionError::SerializedColumn {
                name: "allowed_extensions", expected: "Array", raw: a.allowed_extensions.clone(),
            }),
        }

        // Assessment requests
        if args.include_assessment_requests {
            let non_digital = matches!(
                a.submission_types.as_deref().unwrap_or("").trim(),
                "on_paper" | "none" | "not_graded" | ""
            );
            let pr_alloc = self.rows.course_peer_review_enabled.contains(&course_id);
            let list: Vec<Value> = self
                .rows
                .viewer_assessment_requests
                .get(&a.id)
                .into_iter()
                .flatten()
                .map(|ar| {
                    let asset_submitted = non_digital || ar.asset_submission_type.is_some();
                    let available = if !asset_submitted {
                        false
                    } else if pr_alloc && !a.peer_review_submission_required {
                        true
                    } else {
                        non_digital || ar.assessor_submission_type.is_some()
                    };
                    let mut m = Map::new();
                    m.insert("workflow_state".into(), Value::String(ar.workflow_state.clone()));
                    if a.anonymous_peer_reviews {
                        m.insert("anonymous_id".into(), opt(ar.asset_anonymous_id.clone()));
                    } else {
                        m.insert("user_id".into(), ar.user_id.into());
                        m.insert("user_name".into(), opt(ar.user_name.clone()));
                    }
                    m.insert("available".into(), available.into());
                    Value::Object(m)
                })
                .collect();
            hash.insert("assessment_requests".into(), Value::Array(list));
        }

        let active_ra = self
            .rows
            .rubric_associations
            .get(&a.id)
            .filter(|ra| ra.workflow_state == "active");

        if args.include_has_rubric {
            hash.insert("has_rubric".into(), active_ra.is_some().into());
        }

        if !has(args.exclude_response_fields, "rubric") {
            if let Some(ra) = active_ra {
                hash.insert("use_rubric_for_grading".into(), ra.use_for_grading.unwrap_or(false).into());
                if let Some(rub) = self.rows.rubrics.get(&ra.rubric_id) {
                    hash.insert(
                        "free_form_criterion_comments".into(),
                        rub.free_form_criterion_comments.unwrap_or(false).into(),
                    );
                    let criteria = self
                        .rows
                        .parsed_rubrics
                        .get(&rub.id)
                        .ok_or(ProjectionError::Missing("rubric not parsed"))?
                        .as_ref()
                        .map_err(|_| ProjectionError::SerializedColumn { name: "data", expected: "Array", raw: rub.data.clone() })?;
                    hash.insert("rubric".into(), Value::Array(self.rubric_criteria_json(criteria)));
                    let mut rs = Map::new();
                    rs.insert("id".into(), rub.id.into());
                    rs.insert("title".into(), opt(rub.title.clone()));
                    rs.insert("points_possible".into(), opt(rub.points_possible));
                    rs.insert(
                        "free_form_criterion_comments".into(),
                        rub.free_form_criterion_comments.unwrap_or(false).into(),
                    );
                    rs.insert("hide_score_total".into(), ra.hide_score_total.unwrap_or(false).into());
                    rs.insert("hide_points".into(), ra.hide_points.unwrap_or(false).into());
                    hash.insert("rubric_settings".into(), Value::Object(rs));
                }
            }
        }

        if args.include_discussion_topic && self.assignment_is_discussion_topic(a) {
            let dt = &self.rows.discussion_topics[&a.id];
            let drows = self
                .rows
                .discussion_rows
                .as_deref()
                .ok_or(ProjectionError::Missing("assignment_json discussion_topic rows missing"))?;
            let topic_row = drows
                .topics
                .get(&dt.id)
                .ok_or(ProjectionError::Missing("assignment_json discussion_topic row missing"))?;
            // the topic's file needs files facts, which only some callers load
            // (`discussion_files_scope`)
            if topic_row
                .attachment_id
                .is_some_and(|att| !self.view.p.facts.files.attachments.contains_key(&att))
            {
                return Err(ProjectionError::Missing("assignment_json discussion_topic with attachment"));
            }
            let dview = View {
                p: self.view.p,
                rows: &drows.base,
                viewer: self.view.viewer,
                domain_root: self.view.domain_root,
                origin: self.view.origin,
            };
            let dv = DiscussionView {
                view: &dview,
                rows: drows,
                encryption_key: self.encryption_key,
                jwt_key: self.jwt_key,
            };
            let dt_json = dv.discussion_topic_api_json(
                dt.id,
                &TopicArgs {
                    include_assignment: false,
                    exclude_messages: exclude_desc,
                    ..TopicArgs::default()
                },
            )?;
            hash.insert("discussion_topic".into(), Value::Object(dt_json));
        }

        // `all_dates`
        if args.include_all_dates {
            // checkpoints: `sub_assignment_overrides` counted, then each
            // `sub_assignments` entry's dates concatenated (Rails has no ORDER BY
            // there; rows come back in id order)
            let sub_ids: Vec<i64> = if a.has_sub_assignments {
                self.rows.sub_assignments.get(&a.id).cloned().unwrap_or_default()
            } else {
                Vec::new()
            };
            let active_count = self
                .rows
                .overrides
                .iter()
                .filter(|o| {
                    o.workflow_state == "active"
                        && o.assignment_id.is_some_and(|id| {
                            if a.has_sub_assignments { sub_ids.contains(&id) } else { id == a.id }
                        })
                })
                .count();
            if active_count < ALL_DATES_LIMIT {
                let mut dates = if a.has_sub_assignments {
                    let mut all = Vec::new();
                    for &sid in &sub_ids {
                        let sub = self.assignment_row(sid);
                        if sub.workflow_state == "deleted" {
                            continue;
                        }
                        all.extend(self.dates_hash_visible_to(sub)?);
                    }
                    all
                } else {
                    self.dates_hash_visible_to(a)?
                };
                if args.include_can_edit {
                    let can_edit = self.assignment_can_edit(a);
                    let periods = self.rows.grading_periods.get(&course_id).map(Vec::as_slice).unwrap_or_default();
                    let constrained = !periods.is_empty() && !self.course_account_membership_allows(course_id);
                    for d in &mut dates {
                        if let Value::Object(m) = d {
                            let due = m.get("due_at").and_then(Value::as_str)
                                .and_then(parse_iso_utc);
                            let closed = date_in_closed_grading_period(due, periods, self.view.p.now());
                            m.insert("in_closed_grading_period".into(), closed.into());
                            m.insert("can_edit".into(), (can_edit && !(closed && constrained)).into());
                        }
                    }
                }
                for d in &mut dates {
                    if let Value::Object(m) = d {
                        let u = m.get("unlock_at").and_then(|v| v.as_str()).and_then(parse_iso_utc);
                        let l = m.get("lock_at").and_then(|v| v.as_str()).and_then(parse_iso_utc);
                        if let Some(avail) = availability_status(u, l, now) {
                            m.insert("availability_status".into(), avail);
                        }
                    }
                }
                hash.insert("all_dates".into(), Value::Array(dates));
            } else {
                hash.insert("all_dates_count".into(), (active_count as i64).into());
                hash.insert("all_dates".into(), json!([]));
            }
        }

        if args.include_can_edit {
            let can_edit = self.assignment_can_edit(a);
            hash.insert("can_edit".into(), can_edit.into());
        }

        if args.include_module_ids {
            if let Some(tags) = self.modulable_tags(a) {
                let mids: Vec<Value> = tags.iter().map(|t| t.context_module_id.into()).collect();
                let mpos: Vec<Value> = tags.iter().map(|t| opt(t.position)).collect();
                hash.insert("module_ids".into(), Value::Array(mids));
                hash.insert("module_positions".into(), Value::Array(mpos));
            }
        }

        hash.insert("published".into(), (a.workflow_state == "published").into());
        if can_manage {
            let can_unpublish = counts.is_none_or(|c| !c.has_student_submissions && !c.has_sub_assignment_submissions);
            hash.insert("unpublishable".into(), can_unpublish.into());
        }
        hash.insert("only_visible_to_overrides".into(), a.only_visible_to_overrides.into());
        let everyone = self.rows.assignment_visible_to_everyone(a);
        hash.insert("visible_to_everyone".into(), everyone.into());

        if args.include_visibility {
            // The group index supplies [] for everyone. Without a preloaded
            // visibility, students_with_visibility can return the whole roster.
            let students = if (everyone && args.empty_visibility_when_everyone)
                || (args.visibility_requires_published && a.workflow_state != "published")
            {
                None
            } else if everyone {
                self.rows.course_students.get(&course_id)
            } else {
                self.rows.visible_students.get(&a.id)
            };
            let vis_ids = students.into_iter().flatten().map(|uid| Value::String(uid.to_string())).collect();
            hash.insert("assignment_visibility".into(), Value::Array(vis_ids));
        }

        // `submission` + `score_statistics`
        let mut single_sub: Option<&adb::Submission> = None;
        if let Some(sub_opt) = args.submission {
            let mut should_show_stats = args.include_score_statistics && self.can_view_score_statistics(a);
            match sub_opt {
                AssignmentSubmission::Many(ids) => {
                    let mut list = Vec::with_capacity(ids.len());
                    let mut any_eligible = false;
                    for &sid in ids {
                        let sr = self.submission_row(sid);
                        if self.submission_eligible_for_score_statistics(sr, a) {
                            any_eligible = true;
                        }
                        if self.rows.defer_submissions { continue; }
                        let sj = self.submission_json(&SubmissionArgs {
                            submission: sid,
                            assignment: a.id,
                            includes: args.submission_includes,
                            exclude_response_fields: args.exclude_response_fields,
                            ..SubmissionArgs::default()
                        })?;
                        list.push(Value::Object(sj));
                    }
                    hash.insert("submission".into(), Value::Array(list));
                    should_show_stats = should_show_stats && any_eligible;
                }
                AssignmentSubmission::One(sid) => {
                    let sr = self.submission_row(sid);
                    single_sub = Some(sr);
                    let sj = if self.rows.defer_submissions { Map::new() } else { self.submission_json(&SubmissionArgs {
                        submission: sid,
                        assignment: a.id,
                        includes: args.submission_includes,
                        exclude_response_fields: args.exclude_response_fields,
                        ..SubmissionArgs::default()
                    })? };
                    hash.insert("submission".into(), Value::Object(sj));
                    should_show_stats = should_show_stats && self.submission_eligible_for_score_statistics(sr, a);
                }
            }
            if should_show_stats {
                if let Some(stats) = self.rows.score_statistics.get(&a.id) {
                    let mut sm = Map::new();
                    sm.insert("min".into(), round1(stats.minimum).into());
                    sm.insert("max".into(), round1(stats.maximum).into());
                    sm.insert("mean".into(), round1(stats.mean).into());
                    // A missing median schedules a refresh after serialization.
                    if stats.median.is_some() && self.view.p.feature_enabled(self.view.p.site_admin(), "enhanced_grade_statistics") {
                        sm.insert("upper_q".into(), round1(stats.upper_q.unwrap_or(0.0)).into());
                        sm.insert("median".into(), round1(stats.median.unwrap_or(0.0)).into());
                        sm.insert("lower_q".into(), round1(stats.lower_q.unwrap_or(0.0)).into());
                    }
                    hash.insert("score_statistics".into(), Value::Object(sm));
                }
            }
        }

        if let Some(bucket) = args.bucket {
            hash.insert("bucket".into(), Value::String(bucket.to_string()));
        }

        locked_json(&mut hash, lock_info.as_ref(), "assignment", Some(course_id), self.view.origin, now)?;

        let dl_course_param = canvas_core::id::GlobalId(course_id).to_param();
        let dl_url = if let Some(q) = quiz {
            let q_param = canvas_core::id::GlobalId(q.id).to_param();
            format!("{}/courses/{dl_course_param}/quizzes/{q_param}/submissions?zip=1", self.view.origin)
        } else {
            let a_param = canvas_core::id::GlobalId(a.id).to_param();
            format!("{}/courses/{dl_course_param}/assignments/{a_param}/submissions?zip=1", self.view.origin)
        };
        hash.insert("submissions_download_url".into(), Value::String(dl_url));

        if let Some(mc_status) = args.master_course_status {
            let topic = self.rows.discussion_topics.get(&a.id);
            self.append_master_course_restriction_data(&mut hash, a, quiz, topic, mc_status)?;
        }

        hash.insert("post_manually".into(), self.assignment_post_manually(a).into());
        hash.insert("anonymous_grading".into(), a.anonymous_grading.unwrap_or(false).into());
        hash.insert("anonymize_students".into(), self.assignment_anonymize_students(a).into());
        hash.insert(
            "new_quizzes_anonymous_participants".into(),
            assignment_new_quizzes_anonymous_participants(a).into(),
        );
        hash.insert(
            "require_lockdown_browser".into(),
            require_lockdown_browser(a).into(),
        );

        if args.include_can_submit && quiz.is_none() && !matches!(args.submission, Some(AssignmentSubmission::Many(_))) {
            let can_submit = assignment_expects_submission(a)
                && lock_info.is_none()
                && self.assignment_grants(a, "submit")
                && single_sub.is_none_or(|s| self.submission_attempts_left(s, a).is_none_or(|n| n > 0));
            hash.insert("can_submit".into(), can_submit.into());
        }

        if args.include_ab_guid {
            if let Some(guids) = a.ab_guid.as_ref().filter(|g| !g.is_empty()) {
                hash.insert("ab_guid".into(), json!(guids));
            } else if let Some(guids) = active_ra.and_then(|ra| self.rows.rubric_guids.get(&ra.rubric_id)) {
                hash.insert("ab_guid".into(), json!(guids));
            } else {
                hash.insert("ab_guid".into(), json!([]));
            }
        }

        hash.insert(
            "restrict_quantitative_data".into(),
            self.restrict_quantitative_data(course_id).into(),
        );

        if let Some(d) = self.rows.durations.get(&a.id)
            && self.rows.course_extras.get(&course_id).is_some_and(|course| course.horizon_course)
            && self.view.p.feature_enabled(AccountId(self.course_account_id(course_id)), "horizon_course_setting")
        {
            hash.insert("estimated_duration".into(), json!({
                "id": d.id, "duration": d.duration, "created_at": time(Some(d.created_at)), "updated_at": time(Some(d.updated_at)),
            }));
        }

        if args.include_peer_review {
            if let Some(&pr_sub_id) = self.rows.peer_review_subs.get(&a.id) {
                let mut sub_args = args.clone();
                sub_args.assignment = pr_sub_id;
                sub_args.include_peer_review = false;
                let pr_json = self.assignment_json(&sub_args)?;
                hash.insert("peer_review_sub_assignment".into(), Value::Object(pr_json));
            } else if self.course_peer_review_allocation_enabled(course_id) {
                hash.insert("peer_review_sub_assignment".into(), Value::Null);
            }
        }

        Ok(hash)
    }

    /// `Api::V1::Assignment#assignments_json`.
    pub fn assignments_json(&self, assignment_ids: &[i64], base_args: &AssignmentArgs) -> Result<Vec<Value>, ProjectionError> {
        let mut out = Vec::with_capacity(assignment_ids.len());
        for &aid in assignment_ids {
            let mut a = base_args.clone();
            a.assignment = aid;
            out.push(Value::Object(self.assignment_json(&a)?));
        }
        Ok(out)
    }

    fn secure_params_jwt(&self, lti_context_id: &str, raw_description: Option<&str>, include_description: bool) -> Result<String, ProjectionError> {
        let key = self.jwt_key.ok_or(ProjectionError::SigningKey)?;
        let header = b64url_nopad(br#"{"typ":"JWT","alg":"HS256"}"#);
        let mut payload_map = Map::new();
        payload_map.insert("lti_assignment_id".into(), Value::String(lti_context_id.to_string()));
        if include_description {
            let truncated = raw_description.map(|d| ruby_truncate(d, 1000, "... (truncated)"));
            payload_map.insert("lti_assignment_description".into(), opt(truncated));
        }
        // Ruby ActiveSupport::JSON.encode escapes `<`, `>`, `&` as `\u003c`, `\u003e`, `\u0026`.
        let raw_json = Value::Object(payload_map).to_string();
        let mut escaped = String::with_capacity(raw_json.len());
        for c in raw_json.chars() {
            match c {
                '<' => escaped.push_str("\\u003c"),
                '>' => escaped.push_str("\\u003e"),
                '&' => escaped.push_str("\\u0026"),
                '\u{2028}' => escaped.push_str("\\u2028"),
                '\u{2029}' => escaped.push_str("\\u2029"),
                _ => escaped.push(c),
            }
        }
        let payload = b64url_nopad(escaped.as_bytes());
        let signing_input = format!("{header}.{payload}");
        let sig = b64url_nopad(&hmac_sha256_bytes(key.as_bytes(), signing_input.as_bytes()));
        Ok(format!("{signing_input}.{sig}"))
    }

    fn lti_resource_link_id(&self, assignment_id: i64) -> Option<String> {
        let tag = self.rows.external_tool_tags.get(&assignment_id)?;
        // `asset_string` under `shard.activate`: Switchman's `id` is shard-local
        let asset_string = format!("content_tag_{}", canvas_core::id::GlobalId(tag.id).local());
        Some(hmac_sha1_hex(self.encryption_key.as_bytes(), asset_string.as_bytes()))
    }

    fn sis_assignment_requirements(&self, a: &adb::Assignment) -> Result<(bool, i64), ProjectionError> {
        if !a.post_to_sis {
            return Ok((false, 255));
        }
        let acct = AccountId(self.course_account_id(a.context_id));
        if !self.view.p.feature_enabled(acct, "new_sis_integrations") {
            return Ok((false, 255));
        }
        let sis_sync = self.view.p.inherited_setting(acct, "sis_syncing", false).0;
        if !sis_sync {
            return Ok((false, 255));
        }
        let due_req = self
            .view
            .p
            .inherited_setting(acct, "sis_require_assignment_due_date", false)
            .0;
        let name_req = self
            .view
            .p
            .inherited_setting(acct, "sis_assignment_name_length", false)
            .0;
        if !name_req {
            return Ok((due_req, 255));
        }
        // AssignmentUtil.assignment_max_name_length reads the inherited
        // setting's :value, stopping at the first locked account.
        let key = "sis_assignment_name_length_input";
        let mut length = 0;
        for id in self.view.p.chain(acct).into_iter().rev() {
            let settings = &self.view.p.account(id).settings;
            let Some(raw) = settings.get(key) else { continue };
            let value = raw.as_hash().and_then(|h| h.iter().find_map(|(k,v)| {
                matches!(k.as_str(), Some(":value" | "value")).then_some(v)
            })).unwrap_or(raw);
            length = value.as_i64().or_else(|| value.as_str()?.parse().ok()).unwrap_or(0);
            if settings.inheritable(key).is_some_and(|(_, locked)| locked) {
                break;
            }
        }
        Ok((due_req, length))
    }

    fn assignment_in_closed_grading_period(&self, a: &adb::Assignment) -> Result<bool, ProjectionError> {
        if !self
            .rows
            .course_extras
            .get(&a.context_id)
            .is_some_and(|c| c.has_closed_grading_periods)
        {
            return Ok(false);
        }
        Ok(self.rows.in_closed_grading_period.contains(&a.id))
    }

    fn can_view_speed_grader(&self, course_id: i64) -> bool {
        let large_roster = self
            .course_settings(course_id)
            .get("large_roster")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| {
                self.view
                    .p
                    .account(AccountId(self.course_root_account_id(course_id)))
                    .settings
                    .truthy("large_course_rosters")
            });
        !large_roster
            && (self.view.course_can(course_id, "manage_grades") || self.view.course_can(course_id, "view_all_grades"))
    }

    fn can_view_score_statistics(&self, a: &adb::Assignment) -> bool {
        if !a.points_possible.is_some_and(|p| p > 0.0) {
            return false;
        }
        let count = self.rows.score_statistics.get(&a.id).map_or(0, |s| s.count);
        let hide_graphs = self.course_settings(a.context_id).truthy("hide_distribution_graphs");
        self.view.course_can(a.context_id, "read_as_admin") || (count >= 5 && !hide_graphs)
    }

    fn restrict_quantitative_data(&self, course_id: i64) -> bool {
        let Some(me) = self.view.viewer else {
            return false;
        };
        let root = AccountId(self.course_root_account_id(course_id));
        if !self.view.p.feature_enabled(root, "restrict_quantitative_data") {
            return false;
        }
        if !self.course_settings(course_id).truthy("restrict_quantitative_data") {
            return false;
        }
        if self.view.account_can(self.course_account_id(course_id), "manage") {
            return false;
        }
        let admin_rights = [
            "read_as_admin",
            "manage_grades",
            "manage_assignments_add",
            "manage_assignments_edit",
            "manage_assignments_delete",
            "manage_course_content_add",
            "manage_course_content_edit",
            "manage_course_content_delete",
        ];
        let _ = me;
        !admin_rights.iter().any(|r| self.view.course_can(course_id, r))
    }

    fn assignment_grants(&self, a: &adb::Assignment, right: &str) -> bool {
        let me = self.view.viewer.map(UserId);
        self.view
            .p
            .facts
            .coursework
            .assignments
            .get(&a.id)
            .is_some_and(|pa| self.view.p.grants(pa, me, right))
    }

    fn assignment_can_edit(&self, a: &adb::Assignment) -> bool {
        if !self.view.course_can(a.context_id, "manage_assignments_edit") {
            return false;
        }
        if !a.moderated_grading {
            return true;
        }
        a.final_grader_id.is_none() || self.view.course_can(a.context_id, "select_final_grade")
    }

    fn modulable_tags(&self, a: &adb::Assignment) -> Option<&[adb::ContextModuleTag]> {
        self.rows.modulable_tags(a)
    }

}

impl AssignmentRows {
    fn assignment_module_ids(&self, a: &adb::Assignment) -> Vec<i64> {
        let (ct, cid) = if let Some(q) = self.quizzes.get(&a.id) {
            ("Quizzes::Quiz", q.id)
        } else if let Some(dt) = self.discussion_topics.get(&a.id) {
            ("DiscussionTopic", dt.id)
        } else if let Some(&wp) = self.wiki_pages.get(&a.id) {
            ("WikiPage", wp)
        } else {
            ("Assignment", a.id)
        };
        let mut out = Vec::new();
        if let Some(tags) = self.module_tags.get(&(ct.to_string(), cid)) {
            for t in tags {
                if self.context_modules.contains_key(&t.context_module_id) && !out.contains(&t.context_module_id) {
                    out.push(t.context_module_id);
                }
            }
        }
        out
    }

    fn all_active_overrides_for(&self, a: &adb::Assignment) -> Vec<&adb::AssignmentOverride> {
        let mod_ids = self.assignment_module_ids(a);
        self
            .overrides
            .iter()
            .filter(|o| {
                o.workflow_state == "active"
                    && (o.assignment_id == Some(a.id)
                        || o.context_module_id.is_some_and(|m| mod_ids.contains(&m)))
            })
            .collect()
    }

    fn assignment_has_overrides(&self, a: &adb::Assignment) -> bool {
        !self.all_active_overrides_for(a).is_empty()
    }

    fn assignment_visible_to_everyone(&self, a: &adb::Assignment) -> bool {
        let ovs = self.all_active_overrides_for(a);
        if ovs.iter().any(|o| o.set_type.as_deref() == Some("Course")) {
            return true;
        }
        if a.only_visible_to_overrides {
            return false;
        }
        let mod_ids = self.assignment_module_ids(a);
        if mod_ids.is_empty() {
            return true;
        }
        mod_ids
            .iter()
            .any(|m| !ovs.iter().any(|o| o.context_module_id == Some(*m)))
    }
}

impl AssignmentView<'_> {
    fn append_master_course_restriction_data(
        &self,
        hash: &mut Map<String, Value>,
        a: &adb::Assignment,
        quiz: Option<&adb::Quiz>,
        topic: Option<&adb::DiscussionTopic>,
        status: MasterCourseStatus,
    ) -> Result<(), ProjectionError> {
        const ASSIGNMENT_LOCK_KEYS: &[&str] = &[
            "content",
            "settings",
            "due_dates",
            "availability_dates",
            "points",
            "state",
        ];
        match status {
            MasterCourseStatus::Child => {
                let Some(mid) = a.migration_id.as_deref().filter(|m| m.starts_with("mastercourse_")) else {
                    return Ok(());
                };
                hash.insert("is_master_course_child_content".into(), Value::Bool(true));
                let raw = self
                    .rows
                    .mc_child_restrictions
                    .get(mid)
                    .and_then(|o| o.as_deref());
                let parsed = yaml_hash_to_json_value(raw)?;
                let obj = match parsed {
                    Value::Object(m) => m,
                    _ => Map::new(),
                };
                let is_restricted = obj.get("all").is_some_and(|v| v == &Value::Bool(true))
                    || ASSIGNMENT_LOCK_KEYS
                        .iter()
                        .any(|k| obj.get(*k).is_some_and(|v| v == &Value::Bool(true)));
                hash.insert("restricted_by_master_course".into(), Value::Bool(is_restricted));
                if is_restricted {
                    hash.insert("master_course_restrictions".into(), Value::Object(obj));
                }
            }
            MasterCourseStatus::Master => {
                let (ct, cid) = if let Some(q) = quiz {
                    ("Quizzes::Quiz", q.id)
                } else if let Some(t) = topic {
                    ("DiscussionTopic", t.id)
                } else if let Some(&wp_id) = self.rows.wiki_pages.get(&a.id) {
                    ("WikiPage", wp_id)
                } else {
                    ("Assignment", a.id)
                };
                hash.insert("is_master_course_master_content".into(), Value::Bool(true));
                let raw = self
                    .rows
                    .mc_master_restrictions
                    .get(&(a.context_id, ct.to_string(), cid))
                    .and_then(|o| o.as_deref());
                let parsed = yaml_hash_to_json_value(raw)?;
                let obj = match parsed {
                    Value::Object(m) => m,
                    _ => Map::new(),
                };
                let is_restricted = obj.values().any(|v| match v {
                    Value::Bool(b) => *b,
                    Value::Null => false,
                    _ => true,
                });
                hash.insert("restricted_by_master_course".into(), Value::Bool(is_restricted));
                if is_restricted {
                    hash.insert("master_course_restrictions".into(), Value::Object(obj));
                }
            }
        }
        Ok(())
    }

    pub fn assignment_visible_to_viewer_with_observed(
        &self,
        a: &adb::Assignment,
        viewer: Option<i64>,
    ) -> bool {
        let is_active_observer = viewer.is_some_and(|uid| {
            self.view.p.facts.coursework.cw_enrollments.iter().any(|e| {
                e.course_id == CourseId(a.context_id)
                    && e.user_id == UserId(uid)
                    && e.kind == canvas_policy::facts::EnrollmentType::Observer
                    && !matches!(
                        e.workflow_state.as_str(),
                        "deleted" | "rejected" | "inactive" | "completed"
                    )
            })
        });
        if is_active_observer {
            // `DifferentiableAssignment.filter`:
            // - observer following no students -> don't filter (except unpublished/deleted still hidden)
            // - observer following students -> visible if visible to self or any observed student
            if matches!(a.workflow_state.as_str(), "deleted" | "unpublished") {
                return false;
            }
            if self.rows.observed_students.is_empty() {
                return true;
            }
            return self.assignment_visible_to_user(a, viewer)
                || self
                    .rows
                    .observed_students
                    .iter()
                    .any(|&sid| self.assignment_visible_to_user(a, Some(sid)));
        }
        self.assignment_visible_to_user(a, viewer)
    }

    /// Student-only visibility for `assignment_visibility` (admin roles do not bypass).
    /// `require_published == true` matches `AssignmentVisibilityService`;
    /// `require_published == false` matches `Assignment#students_with_visibility`.
    pub fn assignment_visible_to_student(&self, a: &adb::Assignment, uid: i64, require_published: bool) -> bool {
        if require_published && a.workflow_state != "published" {
            return false;
        }
        if a.workflow_state == "deleted" {
            return false;
        }
        if self.rows.assignment_visible_to_everyone(a) {
            return true;
        }
        self.assignment_visible_to_student_overrides(a, uid)
    }

    pub fn assignment_visible_to_user(&self, a: &adb::Assignment, user_id: Option<i64>) -> bool {
        if let Some(uid) = user_id {
            // Check admin/teacher/public first.
            let c = &self.view.p.facts.courses[&CourseId(a.context_id)];
            if [
                "read_as_admin",
                "manage_grades",
                "manage_assignments_add",
                "manage_assignments_edit",
                "manage_assignments_delete",
            ]
            .iter()
            .any(|r| self.view.p.grants(c, Some(UserId(uid)), r))
            {
                return true;
            }
        }
        if matches!(a.workflow_state.as_str(), "deleted" | "unpublished") {
            return false;
        }
        if self.rows.assignment_visible_to_everyone(a) {
            return true;
        }
        user_id.is_some_and(|uid| self.assignment_visible_to_student_overrides(a, uid))
    }

    fn assignment_visible_to_student_overrides(&self, a: &adb::Assignment, uid: i64) -> bool {
        // Check student enrollments + overrides via Policy's coursework facts.
        let cw = &self.view.p.facts.coursework;
        let student_secs: Vec<i64> = cw
            .cw_enrollments
            .iter()
            .filter(|e| {
                e.course_id == CourseId(a.context_id)
                    && e.user_id == UserId(uid)
                    && matches!(
                        e.kind,
                        canvas_policy::facts::EnrollmentType::Student
                            | canvas_policy::facts::EnrollmentType::StudentView
                    )
                    && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
            })
            .map(|e| e.course_section_id)
            .collect();
        if student_secs.is_empty() {
            return false;
        }
        let all_ovs = self.rows.all_active_overrides_for(a);
        let mut visible = all_ovs.iter().any(|o| {
            o.set_type.as_deref() == Some("Group")
                && !o.unassign_item
                && o.set_id.is_some_and(|gid| {
                    cw.groups.get(&gid).is_some_and(|g| !g.deleted())
                        && cw
                            .group_memberships
                            .iter()
                            .any(|gm| gm.group_id == gid && gm.user_id == UserId(uid))
                })
        });
        if !visible {
            visible = all_ovs.iter().any(|o| {
                o.set_type.as_deref() == Some("CourseSection")
                    && !o.unassign_item
                    && o.set_id.is_some_and(|s| student_secs.contains(&s))
            });
        }
        if visible {
            let unassigned_sec = all_ovs.iter().any(|o| {
                o.assignment_id == Some(a.id)
                    && o.set_type.as_deref() == Some("CourseSection")
                    && o.unassign_item
                    && o.set_id.is_some_and(|s| student_secs.contains(&s))
            });
            if unassigned_sec {
                visible = false;
            }
        }
        if !visible {
            visible = all_ovs.iter().any(|o| {
                o.set_type.as_deref() == Some("ADHOC")
                    && !o.unassign_item
                    && self
                        .rows
                        .override_students
                        .get(&o.id)
                        .is_some_and(|us| us.contains(&uid))
            });
        }
        if visible {
            let unassigned_adhoc = all_ovs.iter().any(|o| {
                o.assignment_id == Some(a.id)
                    && o.set_type.as_deref() == Some("ADHOC")
                    && o.unassign_item
                    && self
                        .rows
                        .override_students
                        .get(&o.id)
                        .is_some_and(|us| us.contains(&uid))
            });
            if unassigned_adhoc {
                visible = false;
            }
        }
        if !visible {
            visible = all_ovs.iter().any(|o| {
                o.assignment_id == Some(a.id)
                    && o.set_type.as_deref() == Some("Course")
                    && o.set_id == Some(a.context_id)
            });
        }
        visible
    }

    /// `AbstractAssignment#low_level_locked_for?(user, check_policies: true)` -> `Option<LockInfo>`.
    pub fn assignment_lock_info(&self, a: &adb::Assignment) -> Result<Option<LockInfo>, ProjectionError> {
        if self.view.course_can(a.context_id, "read_as_admin") {
            return Ok(None);
        }
        self.assignment_lock_info_unchecked(a)
    }

    /// [`Self::assignment_lock_info`] without `check_policies` (`locked_for?(user)`).
    pub fn assignment_lock_info_unchecked(&self, a: &adb::Assignment) -> Result<Option<LockInfo>, ProjectionError> {
        let course_id = a.context_id;
        let now = self.view.p.now();
        let (unlock_at, lock_at, _) = self.overridden_dates_for(a, self.view.viewer);
        let paces = self.course_enable_paces(course_id);
        let asset_prefix = match a.kind.as_str() {
            "PeerReviewSubAssignment" => "peer_review_sub_assignment",
            "SubAssignment" => "sub_assignment",
            _ => "assignment",
        };
        let asset_string = format!("{asset_prefix}_{}", a.id);

        if !paces && unlock_at.is_some_and(|u| u > now.into()) {
            return Ok(Some(LockInfo {
                asset_string,
                unlock_at,
                lock_at: None,
                can_view: None,
                context_module: None,
                manually_locked: None,
                missing_permission: None,
            }));
        }
        if a.could_be_locked && let Some(lock) = self.module_item_lock(a, &asset_string)? {
            return Ok(Some(lock));
        }
        if !paces && lock_at.is_some_and(|l| l < now.into()) {
            return Ok(Some(LockInfo {
                asset_string,
                unlock_at: None,
                lock_at,
                can_view: Some(true),
                context_module: None,
                manually_locked: None,
                missing_permission: None,
            }));
        }
        if self.assignment_is_discussion_topic(a) {
            let dt = &self.rows.discussion_topics[&a.id];
            let dt_asset = format!("discussion_topic_{}", dt.id);
            if dt.locked == Some(true) {
                return Ok(Some(LockInfo {
                    asset_string: dt_asset,
                    unlock_at: None,
                    lock_at: None,
                    can_view: Some(true),
                    context_module: None,
                    manually_locked: None,
                    missing_permission: None,
                }));
            }
            if dt.delayed_post_at.is_some_and(|d| d > now) {
                return Ok(Some(LockInfo {
                    asset_string: dt_asset,
                    unlock_at: dt.delayed_post_at.map(Into::into),
                    lock_at: None,
                    can_view: None,
                    context_module: None,
                    manually_locked: None,
                    missing_permission: None,
                }));
            }
            if dt.lock_at.is_some_and(|l| l < now) {
                return Ok(Some(LockInfo {
                    asset_string: dt_asset,
                    unlock_at: None,
                    lock_at: dt.lock_at.map(Into::into),
                    can_view: Some(true),
                    context_module: None,
                    manually_locked: None,
                    missing_permission: None,
                }));
            }
        }
        if self.assignment_is_quiz(a) {
            let q = &self.rows.quizzes[&a.id];
            if self.view.viewer.is_some_and(|uid| q.manually_unlocked_user_ids.contains(&uid)) {
                return Ok(None);
            }
            let q_asset = format!("quizzes:quiz_{}", q.id);
            if !paces && q.unlock_at.is_some_and(|u| u > now) {
                return Ok(Some(LockInfo {
                    asset_string: q_asset,
                    unlock_at: q.unlock_at.map(Into::into),
                    lock_at: None,
                    can_view: None,
                    context_module: None,
                    manually_locked: None,
                    missing_permission: None,
                }));
            }
            if !paces && q.lock_at.is_some_and(|l| l <= now) {
                return Ok(Some(LockInfo {
                    asset_string: q_asset,
                    unlock_at: None,
                    lock_at: q.lock_at.map(Into::into),
                    can_view: Some(true),
                    context_module: None,
                    manually_locked: None,
                    missing_permission: None,
                }));
            }
            if let Some(lock) = self.module_item_lock(a, &q_asset)? {
                return Ok(Some(lock));
            }
            let course_public = self.view.p.facts.courses[&CourseId(course_id)].is_public;
            if !course_public && !self.view.course_can(course_id, "participate_as_student") {
                return Ok(Some(LockInfo {
                    asset_string: q_asset,
                    unlock_at: None,
                    lock_at: None,
                    can_view: None,
                    context_module: None,
                    manually_locked: None,
                    missing_permission: Some("participate_as_student".into()),
                }));
            }
        }
        Ok(None)
    }

    /// A quiz checks its own module tags even when its assignment has
    /// could_be_locked=false. The asset named in lock_info follows the caller.
    fn module_item_lock(&self, a: &adb::Assignment, asset: &str) -> Result<Option<LockInfo>, ProjectionError> {
        let now = self.view.p.now();
        if let Some(tags) = self.modulable_tags(a) {
            // `locked_by_module_item?`: locked only when every tag is locked; the lock
            // names the first tag's module.
            let mut all_locked = !tags.is_empty();
            for tag in tags {
                let Some(cm) = self.rows.context_modules.get(&tag.context_module_id) else {
                    all_locked = false;
                    break;
                };
                let locked = if cm.workflow_state == "unpublished" || cm.unlock_at.is_some_and(|u| u > now) {
                    true
                } else if cm.prerequisites.as_deref().is_some_and(|p| !p.trim().is_empty() && p.trim() != "--- []")
                    || cm.require_sequential_progress == Some(true)
                {
                    match self.rows.module_tag_locks.as_ref().and_then(|m| m.get(&tag.id)) {
                        Some(&l) => l,
                        None if self.view.viewer.is_none() => true,
                        None => {
                            return Err(ProjectionError::AssignmentLock(a.id));
                        }
                    }
                } else {
                    false
                };
                if !locked {
                    all_locked = false;
                    break;
                }
            }
            if all_locked {
                let cm = &self.rows.context_modules[&tags[0].context_module_id];
                return Ok(Some(LockInfo {
                    asset_string: asset.to_owned(),
                    unlock_at: None,
                    lock_at: None,
                    can_view: None,
                    context_module: Some(ContextModuleLock {
                        id: cm.id,
                        name: cm.name.clone(),
                        context_type: cm.context_type.clone(),
                        context_id: cm.context_id,
                        workflow_state: cm.workflow_state.clone(),
                        unlock_at: cm.unlock_at.map(Into::into),
                    }),
                    manually_locked: None,
                    missing_permission: None,
                }));
            }
        }
        Ok(None)
    }

    /// Computes overridden `(unlock_at, lock_at, due_at)` matching `AssignmentOverrideApplicator`.
    pub fn overridden_dates_for(
        &self,
        a: &adb::Assignment,
        user: Option<i64>,
    ) -> (Option<WideTime>, Option<WideTime>, Option<WideTime>) {
        let Some(uid) = user else {
            return (a.unlock_at, a.lock_at, a.due_at);
        };
        let all_ovs = self.rows.all_active_overrides_for(a);
        if all_ovs.is_empty() {
            return (a.unlock_at, a.lock_at, a.due_at);
        }
        let overrides = self.overrides_for_user(a, uid, &all_ovs);
        let overrides: Vec<&adb::AssignmentOverride> = overrides
            .into_iter()
            .take_while(|o| !o.unassign_item)
            .collect();
        if overrides.is_empty() {
            return (a.unlock_at, a.lock_at, a.due_at);
        }

        let cw = &self.view.p.facts.coursework;
        let course_id = CourseId(a.context_id);
        let deprioritize = self.view.p.feature_enabled(
            self.view.p.site_admin(),
            "deprioritize_section_overrides_for_nonactive_enrollments",
        );
        let is_nonactive = |o: &adb::AssignmentOverride| -> bool {
            if !deprioritize || o.set_type.as_deref() != Some("CourseSection") {
                return false;
            }
            let Some(sec_id) = o.set_id else { return false };
            cw.cw_enrollments
                .iter()
                .filter(|e| {
                    e.course_id == course_id
                        && e.user_id == UserId(uid)
                        && e.workflow_state != "deleted"
                        && e.course_section_id == sec_id
                })
                .last()
                .map(|e| e.workflow_state.as_str())
                .is_some_and(|s| s != "active")
        };

        let is_admin = self.user_has_been_admin(a.context_id, uid) || self.user_has_no_enrollments(a.context_id, uid);
        let now = self.view.p.now();

        let pick_date = |ovs: Vec<&adb::AssignmentOverride>,
                         base: Option<WideTime>,
                         get: fn(&adb::AssignmentOverride) -> Option<NaiveDateTime>,
                         take_max: bool,
                         is_lock_at: bool|
         -> Option<WideTime> {
            let (nonactive, active): (Vec<_>, Vec<_>) = ovs.into_iter().partition(|o| is_nonactive(o));
            let pool = if !active.is_empty() {
                Some(active)
            } else if a.only_visible_to_overrides && !nonactive.is_empty() {
                Some(nonactive)
            } else {
                None
            };
            let Some(pool) = pool else { return base };
            let selected = if let Some(adhoc) = pool.iter().find(|o| o.set_type.as_deref() == Some("ADHOC")) {
                if is_lock_at && is_admin { None } else { Some(*adhoc) }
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
                Some(o) if !o.unassign_item => get(o).map(Into::into),
                _ => base,
            }
        };

        let unlock_ovs: Vec<&adb::AssignmentOverride> = overrides
            .iter()
            .copied()
            .filter(|o| {
                o.unlock_at_overridden
                    && !(o.set_type.as_deref() != Some("ADHOC")
                        && o.lock_at_overridden
                        && o.lock_at.is_some_and(|l| l <= now))
            })
            .collect();
        let unlock_at = pick_date(unlock_ovs, a.unlock_at, |o| o.unlock_at, false, false);

        let lock_ovs: Vec<&adb::AssignmentOverride> = overrides
            .iter()
            .copied()
            .filter(|o| o.lock_at_overridden)
            .collect();
        let lock_at = pick_date(lock_ovs, a.lock_at, |o| o.lock_at, true, true);

        let all_from_modules = overrides.iter().all(|o| o.context_module_id.is_some());
        let due_ovs: Vec<&adb::AssignmentOverride> = if all_from_modules {
            overrides.clone()
        } else {
            overrides.iter().copied().filter(|o| o.due_at_overridden).collect()
        };
        let mut due_at = pick_date(due_ovs, a.due_at, |o| o.due_at, true, false);

        // `learning_object.is_a?(Assignment) || ... PeerReviewSubAssignment`: a checkpoint's
        // `SubAssignment` keeps the overridden date for teachers too
        if is_admin
            && a.kind != "SubAssignment"
            && ["manage_assignments_add", "manage_assignments_edit", "manage_assignments_delete"]
                .iter()
                .any(|r| self.view.course_can(a.context_id, r))
        {
            let mut ov_secs: Vec<i64> = overrides
                .iter()
                .filter(|o| o.set_type.as_deref() == Some("CourseSection"))
                .filter_map(|o| o.set_id)
                .collect();
            ov_secs.sort();
            let mut course_secs = cw
                .active_course_sections
                .get(&course_id)
                .cloned()
                .unwrap_or_default();
            course_secs.sort();
            if ov_secs != course_secs {
                let course_ov_due = overrides
                    .iter()
                    .find(|o| o.set_type.as_deref() == Some("Course"))
                    .and_then(|o| o.due_at);
                let base_or_course = course_ov_due.map(Into::into).or(a.due_at);
                due_at = match (base_or_course, due_at) {
                    (Some(x), Some(y)) => Some(x.max(y)),
                    _ => None,
                };
            }
        }
        (unlock_at, lock_at, due_at)
    }

    /// `AssignmentsHelper#due_at(assignment, user)` for the viewer: "Multiple Due Dates"
    /// when `multiple_due_dates_apply_to?` and `dates_hash_visible_to` has more than one
    /// date, else `single_due_at`'s date (`None`: "No Due Date").
    pub fn due_at_label_date(&self, a: &adb::Assignment) -> Result<DueAtLabel, ProjectionError> {
        let all = self.rows.all_active_overrides_for(a);
        let uid = self.view.viewer;
        let multiple = match uid {
            Some(u) if self.user_has_been_student(a.context_id, u) => false,
            Some(u) if self.view.p.facts.coursework.cw_enrollments.iter().any(|e| {
                e.course_id == CourseId(a.context_id) && e.user_id == UserId(u)
                    && e.kind == canvas_policy::facts::EnrollmentType::Observer
                    && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
            }) => {
                let mut ids = HashSet::new();
                for stu in self.observed_students(a.context_id, u) {
                    let overrides = self.overrides_for_user(a, stu, &all);
                    if overrides.is_empty() && !a.only_visible_to_overrides {
                        ids.insert(None);
                    }
                    ids.extend(overrides.into_iter().map(|o| Some(o.id)));
                }
                ids.len() > 1
            }
            Some(u) if self.user_has_been_admin(a.context_id, u) => {
                let mut dates: HashSet<_> = self.overrides_for_user(a, u, &all).iter()
                    .filter(|o| o.context_module_id.is_none())
                    .map(|o| o.due_at.map(|d| d.and_utc().timestamp() as i128)).collect();
                if !a.only_visible_to_overrides {
                    dates.insert(a.due_at.map(WideTime::unix_seconds));
                }
                dates.len() > 1
            }
            Some(u) if !self.user_has_no_enrollments(a.context_id, u) => false,
            _ => all.len() + usize::from(!a.only_visible_to_overrides) > 1,
        };
        if multiple && self.dates_hash_visible_to(a)?.len() > 1 {
            return Ok(DueAtLabel::Multiple);
        }
        let due = self.overridden_dates_for(a, uid).2.or_else(|| {
            self.overrides_for_user(a, uid?, &all).into_iter()
                .take_while(|o| !o.unassign_item).find_map(|o| o.due_at).map(Into::into)
        });
        Ok(DueAtLabel::Single(due))
    }

    /// The `due_at`s of `dates_hash_visible_to(viewer)`, in its order.
    pub fn visible_due_dates(&self, a: &adb::Assignment) -> Result<Vec<Option<WideTime>>, ProjectionError> {
        self.dates_hash_visible_to(a)?
            .iter()
            .map(|d| match d.get("due_at").and_then(Value::as_str) {
                None => Ok(None),
                Some(s) => parse_iso_utc(s).map(Some).ok_or(ProjectionError::Missing("due_at date format")),
            })
            .collect()
    }

    fn user_has_been_admin(&self, course_id: i64, uid: i64) -> bool {
        self.view.p.facts.coursework.cw_enrollments.iter().any(|e| {
            e.course_id == CourseId(course_id)
                && e.user_id == UserId(uid)
                && matches!(
                    e.kind,
                    canvas_policy::facts::EnrollmentType::Teacher
                        | canvas_policy::facts::EnrollmentType::Ta
                        | canvas_policy::facts::EnrollmentType::Designer
                )
                && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
        })
    }

    fn user_has_been_student(&self, course_id: i64, uid: i64) -> bool {
        self.view.p.facts.coursework.cw_enrollments.iter().any(|e| {
            e.course_id == CourseId(course_id)
                && e.user_id == UserId(uid)
                && matches!(
                    e.kind,
                    canvas_policy::facts::EnrollmentType::Student
                        | canvas_policy::facts::EnrollmentType::StudentView
                )
                && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
        })
    }

    fn user_has_no_enrollments(&self, course_id: i64, uid: i64) -> bool {
        !self.view.p.facts.coursework.cw_enrollments.iter().any(|e| {
            e.course_id == CourseId(course_id)
                && e.user_id == UserId(uid)
                && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
        })
    }

    /// `DatesOverridable#overrides_for(user, ensure_set_not_empty: true)`, or `None` for an
    /// assignment missing from the loaded rows.
    pub fn overrides_for_viewer(
        &self,
        assignment_id: i64,
        uid: i64,
    ) -> Option<Vec<&adb::AssignmentOverride>> {
        let a = self.rows.assignments.get(&assignment_id)?;
        let all = self.rows.all_active_overrides_for(a);
        let is_admin = (self.user_has_been_admin(a.context_id, uid) || self.user_has_no_enrollments(a.context_id, uid))
            && self.view.course_can(a.context_id, "read_as_admin");
        let cw = &self.view.p.facts.coursework;
        let current = |u: &i64| {
            cw.cw_enrollments.iter().any(|e| {
                e.course_id == CourseId(a.context_id)
                    && e.user_id == UserId(*u)
                    && !matches!(e.workflow_state.as_str(), "rejected" | "completed" | "deleted" | "inactive")
            })
        };
        let is_adhoc = |o: &adb::AssignmentOverride| o.set_type.as_deref() == Some("ADHOC");
        let mut ovs: Vec<&adb::AssignmentOverride> = self
            .overrides_for_user(a, uid, &all)
            .into_iter()
            .filter(|o| {
                !is_adhoc(o)
                    || self.rows.override_students.get(&o.id).is_some_and(|us| us.iter().any(current))
            })
            .collect();
        if ovs.len() <= 1 {
            return Some(ovs);
        }
        // Observer overrides were collected in student order. Sorting the
        // flattened result would move one student's section ahead of another's group.
        if !is_admin && !self.observed_students(a.context_id, uid).is_empty() {
            return Some(ovs);
        }
        // admin: one query for non-ADHOC, then ADHOC; otherwise ADHOC, Group, CourseSection,
        // Course. Rails reads each with no ORDER BY; ids order them here.
        let rank = |o: &adb::AssignmentOverride| match o.set_type.as_deref() {
            Some("ADHOC") => if is_admin { 1 } else { 0 },
            _ if is_admin => 0,
            Some("Group") => 1,
            Some("CourseSection") => 2,
            Some("Course") => 3,
            _ => 4,
        };
        ovs.sort_by_key(|o| (rank(o), o.id));
        Some(ovs)
    }

    /// `ObserverEnrollment.observed_students` groups the course's student
    /// enrollments by user, after filtering by observer association.
    fn observed_students(&self, course: i64, uid: i64) -> Vec<i64> {
        use canvas_policy::facts::EnrollmentType::{Observer, Student, StudentView};
        let enrollments = &self.view.p.facts.coursework.cw_enrollments;
        let associated: HashSet<_> = enrollments.iter()
            .filter(|e| e.course_id == CourseId(course) && e.user_id == UserId(uid)
                && e.kind == Observer && !matches!(e.workflow_state.as_str(), "deleted" | "rejected"))
            .filter_map(|e| e.associated_user_id)
            .collect();
        let mut seen = HashSet::new();
        enrollments.iter()
            .filter(|e| e.course_id == CourseId(course) && associated.contains(&e.user_id)
                && matches!(e.kind, Student | StudentView)
                && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "completed" | "inactive")
                && seen.insert(e.user_id))
            .map(|e| e.user_id.0)
            .collect()
    }

    pub fn overrides_for_user<'r>(
        &self,
        a: &adb::Assignment,
        uid: i64,
        all_ovs: &[&'r adb::AssignmentOverride],
    ) -> Vec<&'r adb::AssignmentOverride> {
        let cw = &self.view.p.facts.coursework;
        let is_admin = (self.user_has_been_admin(a.context_id, uid) || self.user_has_no_enrollments(a.context_id, uid))
            && self.view.course_can(a.context_id, "read_as_admin");
        if is_admin {
            let limited_secs: Vec<i64> = cw
                .cw_enrollments
                .iter()
                .filter(|e| {
                    e.course_id == CourseId(a.context_id)
                        && e.user_id == UserId(uid)
                        && e.limit_privileges_to_course_section
                        && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
                })
                .map(|e| e.course_section_id)
                .collect();
            let all_limited = !limited_secs.is_empty()
                && cw
                    .cw_enrollments
                    .iter()
                    .filter(|e| {
                        e.course_id == CourseId(a.context_id)
                            && e.user_id == UserId(uid)
                            && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
                    })
                    .all(|e| e.limit_privileges_to_course_section);
            let visible_enrolled_users: HashSet<i64> = cw
                .cw_enrollments
                .iter()
                .filter(|e| {
                    e.course_id == CourseId(a.context_id)
                        && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
                        && (!all_limited || limited_secs.contains(&e.course_section_id))
                })
                .map(|e| e.user_id.0)
                .collect();
            return all_ovs
                .iter()
                .copied()
                .filter(|o| match o.set_type.as_deref() {
                    Some("CourseSection") => !all_limited || o.set_id.is_some_and(|s| limited_secs.contains(&s)),
                    Some("ADHOC") => self
                        .rows
                        .override_students
                        .get(&o.id)
                        .is_some_and(|us| us.iter().any(|u| visible_enrolled_users.contains(u))),
                    _ => true,
                })
                .collect();
        }
        let observed_students = self.observed_students(a.context_id, uid);
        if !observed_students.is_empty() {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            // Include user's own ADHOC override first, then observed students' overrides.
            for o in all_ovs {
                if o.set_type.as_deref() == Some("ADHOC")
                    && self
                        .rows
                        .override_students
                        .get(&o.id)
                        .is_some_and(|us| us.contains(&uid))
                    && seen.insert(o.id)
                {
                    out.push(*o);
                }
            }
            for stu in observed_students {
                let mut student = self.student_overrides(a, stu, all_ovs);
                student.sort_by_key(|o| match o.set_type.as_deref() {
                    Some("ADHOC") => 0,
                    Some("Group") => 1,
                    Some("CourseSection") => 2,
                    _ => 3,
                });
                for o in student {
                    if seen.insert(o.id) {
                        out.push(o);
                    }
                }
            }
            return out;
        }
        self.student_overrides(a, uid, all_ovs)
    }

    fn student_overrides<'r>(
        &self,
        a: &adb::Assignment,
        uid: i64,
        all_ovs: &[&'r adb::AssignmentOverride],
    ) -> Vec<&'r adb::AssignmentOverride> {
        let cw = &self.view.p.facts.coursework;
        let is_student = self.user_has_been_student(a.context_id, uid);
        let first_cat_group: Option<i64> = if !is_student {
            a.group_category_id.and_then(|cat_id| {
                self.rows
                    .groups
                    .values()
                    .filter(|g| g.group_category_id == Some(cat_id))
                    .map(|g| g.id)
                    .min()
            })
        } else {
            None
        };
        let student_secs: Vec<i64> = cw
            .cw_enrollments
            .iter()
            .filter(|e| {
                e.course_id == CourseId(a.context_id)
                    && e.user_id == UserId(uid)
                    && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
            })
            .map(|e| e.course_section_id)
            .collect();
        let mut out = Vec::new();
        for o in all_ovs {
            let matches = match o.set_type.as_deref() {
                Some("ADHOC") => self
                    .rows
                    .override_students
                    .get(&o.id)
                    .is_some_and(|us| us.contains(&uid)),
                Some("Group") => {
                    if is_student {
                        o.set_id.is_some_and(|gid| {
                            cw.group_memberships
                                .iter()
                                .any(|gm| gm.group_id == gid && gm.user_id == UserId(uid))
                        })
                    } else {
                        o.set_id.is_some() && o.set_id == first_cat_group
                    }
                }
                Some("CourseSection") => o.set_id.is_some_and(|s| student_secs.contains(&s)),
                Some("Course") => o.set_id == Some(a.context_id),
                _ => false,
            };
            if matches {
                out.push(*o);
            }
        }
        out
    }

    /// `Api::V1::AssignmentOverride#assignment_overrides_json`.
    pub fn assignment_overrides_json(&self, overrides: &[&adb::AssignmentOverride]) -> Result<Vec<Value>, ProjectionError> {
        let mut out = Vec::with_capacity(overrides.len());
        for &o in overrides {
            out.push(Value::Object(self.assignment_override_json(o)?));
        }
        Ok(out)
    }

    /// `Api::V1::AssignmentOverride#assignment_override_json`.
    pub fn assignment_override_json(&self, o: &adb::AssignmentOverride) -> Json {
        let mut m = Map::new();
        m.insert("id".into(), o.id.into());
        m.insert("title".into(), o.title.clone().into());
        m.insert("unassign_item".into(), o.unassign_item.into());
        if let Some(pid) = o.parent_override_id {
            m.insert("parent_override_id".into(), pid.into());
        }
        if let Some(aid) = o.assignment_id {
            m.insert("assignment_id".into(), aid.into());
        }
        if let Some(qid) = o.quiz_id {
            m.insert("quiz_id".into(), qid.into());
        }
        if let Some(cmid) = o.context_module_id {
            m.insert("context_module_id".into(), cmid.into());
        }
        if let Some(dtid) = o.discussion_topic_id {
            m.insert("discussion_topic_id".into(), dtid.into());
        }
        if let Some(wpid) = o.wiki_page_id {
            m.insert("wiki_page_id".into(), wpid.into());
        }
        if let Some(attid) = o.attachment_id {
            m.insert("attachment_id".into(), attid.into());
        }
        if o.due_at_overridden {
            m.insert("due_at".into(), time(o.due_at));
            m.insert("all_day".into(), opt(o.all_day));
            m.insert(
                "all_day_date".into(),
                o.all_day_date.map_or(Value::Null, |d| Value::String(d.format("%Y-%m-%d").to_string())),
            );
        }
        if o.unlock_at_overridden {
            m.insert("unlock_at".into(), time(o.unlock_at));
        }
        if o.lock_at_overridden {
            m.insert("lock_at".into(), time(o.lock_at));
        }
        match o.set_type.as_deref() {
            Some("ADHOC") => {
                let raw_sids: Vec<i64> = self
                    .rows
                    .override_students
                    .get(&o.id)
                    .cloned()
                    .unwrap_or_default();
                let course_id = o
                    .assignment_id
                    .and_then(|aid| self.rows.assignments.get(&aid).map(|a| a.context_id));
                let filtered = if let (Some(uid), Some(cid)) = (self.view.viewer, course_id) {
                    let cw = &self.view.p.facts.coursework;
                    let viewer_enrs: Vec<_> = cw
                        .cw_enrollments
                        .iter()
                        .filter(|e| {
                            e.course_id == CourseId(cid)
                                && e.user_id == UserId(uid)
                                && !matches!(
                                    e.workflow_state.as_str(),
                                    "deleted" | "rejected" | "inactive" | "completed"
                                )
                        })
                        .collect();
                    let has_read_roster = self.view.course_can(cid, "read_roster");
                    let has_admin = [
                        "read_as_admin",
                        "view_all_grades",
                        "manage_grades",
                        "manage_students",
                        "allow_course_admin_actions",
                    ]
                    .iter()
                    .any(|r| self.view.course_can(cid, r));
                    let visibility_limited_to_section = !viewer_enrs.is_empty()
                        && viewer_enrs
                            .iter()
                            .all(|e| e.limit_privileges_to_course_section);
                    let current_enrs = cw.cw_enrollments.iter().filter(|e| {
                        e.course_id == CourseId(cid)
                            && !matches!(
                                e.workflow_state.as_str(),
                                "deleted" | "rejected" | "inactive" | "completed"
                            )
                    });
                    let is_limited_kind = |k: canvas_policy::facts::EnrollmentType| {
                        matches!(
                            k,
                            canvas_policy::facts::EnrollmentType::Student
                                | canvas_policy::facts::EnrollmentType::Teacher
                                | canvas_policy::facts::EnrollmentType::Ta
                                | canvas_policy::facts::EnrollmentType::StudentView
                        )
                    };
                    let visible_users: HashSet<i64> = if !has_read_roster && !has_admin {
                        // :restricted -> user + observed students
                        let mut allowed: HashSet<i64> = viewer_enrs
                            .iter()
                            .filter_map(|e| e.associated_user_id.map(|u| u.0))
                            .collect();
                        allowed.insert(uid);
                        current_enrs
                            .filter(|e| allowed.contains(&e.user_id.0))
                            .map(|e| e.user_id.0)
                            .collect()
                    } else if visibility_limited_to_section {
                        let my_sections: HashSet<_> =
                            viewer_enrs.iter().map(|e| e.course_section_id).collect();
                        current_enrs
                            .filter(|e| {
                                my_sections.contains(&e.course_section_id)
                                    && (has_admin || is_limited_kind(e.kind))
                            })
                            .map(|e| e.user_id.0)
                            .collect()
                    } else if has_admin {
                        // :full
                        current_enrs.map(|e| e.user_id.0).collect()
                    } else {
                        // :limited
                        current_enrs
                            .filter(|e| is_limited_kind(e.kind))
                            .map(|e| e.user_id.0)
                            .collect()
                    };
                    raw_sids
                        .into_iter()
                        .filter(|id| visible_users.contains(id))
                        .collect()
                } else {
                    raw_sids
                };
                let sids: Vec<Value> = filtered.into_iter().map(Into::into).collect();
                m.insert("student_ids".into(), Value::Array(sids));
            }
            Some("Group") => {
                let gid = o.set_id.ok_or(ProjectionError::Missing("Group override without set_id"))?;
                let g = self.rows.groups.get(&gid).ok_or(ProjectionError::Missing("Group override group not loaded"))?;
                m.insert("group_id".into(), gid.into());
                m.insert("non_collaborative".into(), g.non_collaborative.into());
                m.insert("group_category_id".into(), opt(g.group_category_id));
                m.insert("title".into(), opt(g.name.clone()));
                if g.non_collaborative {
                    let can_read = self
                        .view
                        .p
                        .facts
                        .group_facts
                        .groups
                        .get(&gid)
                        .is_some_and(|pg| self.view.p.grants(pg, self.view.viewer.map(UserId), "read"));
                    if !can_read {
                        m.shift_remove("title");
                    }
                }
            }
            Some("CourseSection") => {
                let sid = o.set_id.ok_or(ProjectionError::Missing("CourseSection override without set_id"))?;
                // a caller's view may carry another serializer's base rows (the
                // discussion edit page), so the override sections this crate loaded
                // are the fallback
                let s = self
                    .view
                    .rows
                    .sections
                    .get(&sid)
                    .or_else(|| self.rows.base.sections.get(&sid))
                    .ok_or(ProjectionError::Missing("CourseSection override section not loaded"))?;
                m.insert("course_section_id".into(), sid.into());
                m.insert("title".into(), s.name.clone().into());
            }
            Some("Course") => {
                m.insert("course_id".into(), opt(o.set_id));
            }
            Some("Noop") => {
                m.insert("noop_id".into(), opt(o.set_id));
            }
            _ => {}
        }
        Ok(m)
    }

    /// `DatesOverridable#dates_hash_visible_to(user)`.
    fn dates_hash_visible_to(&self, a: &adb::Assignment) -> Result<Vec<Value>, ProjectionError> {
        let all_ovs = self.rows.all_active_overrides_for(a);
        let observed = self.view.viewer.filter(|&uid| !self.user_has_been_admin(a.context_id, uid))
            .map(|uid| self.observed_students(a.context_id, uid)).unwrap_or_default();
        let mut student_for_group = HashMap::new();
        // `observed_student_due_dates`: each observed student's `all_dates_visible_to`
        // (their overrides, plus the base dates when they have none), flattened and uniq'd.
        let mut observer_base: Option<bool> = None;
        let (user_ovs, filter_group_titles): (Vec<&adb::AssignmentOverride>, bool) = match self.view.viewer {
            None => (all_ovs.clone(), false),
            Some(_) if !observed.is_empty() => {
                let mut seen = HashSet::new();
                let mut ovs = Vec::new();
                let mut base = false;
                for &stu in &observed {
                    let so = self.overrides_for_user(a, stu, &all_ovs);
                    for o in so.iter().filter(|o| o.set_type.as_deref() == Some("Group")) {
                        student_for_group.entry(o.id).or_insert(stu);
                    }
                    if !a.only_visible_to_overrides && (so.is_empty() || self.user_has_been_admin(a.context_id, stu)) {
                        base = true;
                    }
                    for o in so {
                        if seen.insert(o.id) {
                            ovs.push(o);
                        }
                    }
                }
                observer_base = Some(base);
                (ovs, false)
            }
            Some(uid) => {
                // Check observer with observed students.
                let has_observer = self.view.p.facts.coursework.cw_enrollments.iter().any(|e| {
                    e.course_id == CourseId(a.context_id)
                        && e.user_id == UserId(uid)
                        && e.kind == canvas_policy::facts::EnrollmentType::Observer
                        && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
                });
                if self.user_has_been_student(a.context_id, uid)
                    || self.user_has_been_admin(a.context_id, uid)
                    || has_observer
                {
                    (self.overrides_for_user(a, uid, &all_ovs), true)
                } else {
                    (all_ovs.clone(), false)
                }
            }
        };

        let is_admin = self
            .view
            .viewer
            .is_none_or(|uid| self.user_has_been_admin(a.context_id, uid) || self.user_has_no_enrollments(a.context_id, uid));
        let include_base =
            observer_base.unwrap_or_else(|| !a.only_visible_to_overrides && (user_ovs.is_empty() || is_admin));

        let mut everyone_overrides: Vec<Map<String, Value>> = Vec::new();
        let mut section_override_ids: Vec<i64> = Vec::new();
        let mut result: Vec<(Option<WideTime>, Map<String, Value>)> = Vec::new();

        // DatesOverridable#get_overridden_assignees counts duplicates
        // before dropping unassignments. Only module targets lose ties.
        let mut targets = HashMap::new();
        let mut students = HashMap::new();
        let mut per_override = HashMap::new();
        if user_ovs.iter().any(|o| o.context_module_id.is_some()) {
            for o in &user_ovs {
                *targets.entry((&o.set_type, o.set_id)).or_insert(0usize) += 1;
                if o.set_type.as_deref() == Some("ADHOC") {
                    let projection = self.assignment_override_json(o)?;
                    let ids: Vec<_> = projection["student_ids"].as_array().into_iter().flatten()
                        .filter_map(Value::as_i64).collect();
                    for &id in &ids {
                        *students.entry(id).or_insert(0usize) += 1;
                    }
                    per_override.insert(o.id, ids);
                }
            }
        }
        let duplicates = students.values().any(|&n| n > 1);
        for o in &user_ovs {
            if o.unassign_item {
                continue;
            }
            let mut title = o.title.clone();
            if o.context_module_id.is_some() {
                match o.set_type.as_deref() {
                    Some("CourseSection" | "Group") if targets[&(&o.set_type, o.set_id)] > 1 => continue,
                    Some("ADHOC") => {
                        let count = per_override[&o.id].iter().filter(|id| students[*id] == 1).count();
                        if count == 0 && duplicates {
                            continue;
                        }
                        if count > 0 {
                            title = format!("{count} students");
                        }
                    }
                    _ => {}
                }
            }
            if o.set_type.as_deref() == Some("CourseSection") {
                if let Some(sid) = o.set_id {
                    section_override_ids.push(sid);
                }
            }
            let mut m = Map::new();
            m.insert("id".into(), o.id.into());
            m.insert("due_at".into(), time(o.due_at));
            m.insert("unlock_at".into(), time(o.unlock_at));
            m.insert("lock_at".into(), time(o.lock_at));
            let student = student_for_group.get(&o.id).copied();
            let hide_group_title = (filter_group_titles || student.is_some())
                && o.set_type.as_deref() == Some("Group")
                && o.set_id.is_some_and(|gid| {
                    !self
                        .view
                        .p
                        .facts
                        .group_facts
                        .groups
                        .get(&gid)
                        .is_some_and(|pg| self.view.p.grants(pg, student.or(self.view.viewer).map(UserId), "read"))
                });
            if !hide_group_title {
                m.insert("title".into(), title.into());
            }
            m.insert("set_type".into(), opt(o.set_type.clone()));
            m.insert("set_id".into(), opt(o.set_id));

            if o.set_type.as_deref() == Some("Course") {
                everyone_overrides.push(m);
            } else {
                result.push((o.due_at.map(Into::into), m));
            }
        }

        if include_base {
            let mut base = Map::new();
            base.insert("due_at".into(), time(a.due_at));
            base.insert("unlock_at".into(), time(a.unlock_at));
            base.insert("lock_at".into(), time(a.lock_at));
            base.insert("base".into(), true.into());
            everyone_overrides.push(base);
        }

        let active_sections_count = self.rows.active_section_counts.get(&a.context_id).copied().unwrap_or(0) as usize;
        let include_everyone = if active_sections_count > 0 {
            !everyone_overrides.is_empty() && section_override_ids.len() != active_sections_count
        } else {
            !everyone_overrides.is_empty()
        };

        if include_everyone {
            if everyone_overrides.len() > 1 {
                everyone_overrides.retain(|m| m.get("base") != Some(&Value::Bool(true)));
            }
            if let Some(mut ev) = everyone_overrides.into_iter().next() {
                let title = if result.is_empty() { "Everyone" } else { "Everyone else" };
                // Match Ruby's slice order: id, due_at, unlock_at, lock_at, title, base, set_type, set_id
                let mut ordered = Map::new();
                for k in ["id", "due_at", "unlock_at", "lock_at"] {
                    if let Some(v) = ev.shift_remove(k) {
                        ordered.insert(k.into(), v);
                    }
                }
                ordered.insert("title".into(), Value::String(title.into()));
                for k in ["base", "set_type", "set_id"] {
                    if let Some(v) = ev.shift_remove(k) {
                        ordered.insert(k.into(), v);
                    }
                }
                let sort_due = ordered.get("due_at").and_then(|v| v.as_str()).and_then(parse_iso_utc);
                result.push((sort_due, ordered));
            }
        }

        if a.kind == "Assignment"
            && a.peer_reviews
            && self.course_peer_review_allocation_enabled(a.context_id)
        {
            if let Some(pr_sub) = self
                .rows
                .peer_review_subs
                .get(&a.id)
                .and_then(|id| self.rows.assignments.get(id))
            {
                let mut pr_ovs_by_parent: HashMap<i64, &adb::AssignmentOverride> = HashMap::new();
                for o in &self.rows.overrides {
                    if o.assignment_id == Some(pr_sub.id) && o.workflow_state == "active" {
                        if let Some(pid) = o.parent_override_id {
                            pr_ovs_by_parent.insert(pid, o);
                        }
                    }
                }
                for (_, m) in &mut result {
                    let is_base = m.get("base") == Some(&Value::Bool(true));
                    let ov_id = if is_base {
                        None
                    } else {
                        m.get("id").and_then(Value::as_i64)
                    };
                    let (due, unlock, lock) = match ov_id.and_then(|id| pr_ovs_by_parent.get(&id)) {
                        Some(po) => (po.due_at.map(Into::into), po.unlock_at.map(Into::into), po.lock_at.map(Into::into)),
                        None => (pr_sub.due_at, pr_sub.unlock_at, pr_sub.lock_at),
                    };
                    m.insert(
                        "peer_review_dates".into(),
                        json!({
                            "due_at": time(due),
                            "unlock_at": time(unlock),
                            "lock_at": time(lock),
                        }),
                    );
                }
            }
        }

        result.sort_by_key(|(due, _)| (due.is_none(), *due));
        Ok(result.into_iter().map(|(_, m)| Value::Object(m)).collect())
    }

    fn rubric_criteria_json(&self, criteria: &[adb::RubricCriterion]) -> Vec<Value> {
        let mut out = Vec::with_capacity(criteria.len());
        for c in criteria {
            let mut m = Map::new();
            for k in ["id", "points", "description", "long_description", "ignore_for_scoring"] {
                if !c.present_keys.iter().any(|pk| pk == k) {
                    continue;
                }
                let v = match k {
                    "id" => opt(c.id.clone()),
                    "points" => c.integer_points.map_or_else(|| opt(c.points), Value::from),
                    "description" => opt(c.description.clone()),
                    "long_description" => opt(c.long_description.clone()),
                    "ignore_for_scoring" => opt(c.ignore_for_scoring),
                    _ => Value::Null,
                };
                m.insert(k.into(), v);
            }
            m.insert("criterion_use_range".into(), c.criterion_use_range.unwrap_or(false).into());
            let mut ratings = Vec::with_capacity(c.ratings.len());
            for r in &c.ratings {
                let mut rm = Map::new();
                for rk in ["id", "points", "description", "long_description"] {
                    if !r.present_keys.iter().any(|pk| pk == rk) {
                        continue;
                    }
                    let v = match rk {
                        "id" => opt(r.id.clone()),
                        "points" => r.integer_points.map_or_else(|| opt(r.points), Value::from),
                        "description" => opt(r.description.clone()),
                        "long_description" => opt(r.long_description.clone()),
                        _ => Value::Null,
                    };
                    rm.insert(rk.into(), v);
                }
                rm.insert(
                    "long_description".into(),
                    Value::String(r.long_description.clone().unwrap_or_default()),
                );
                ratings.push(Value::Object(rm));
            }
            m.insert("ratings".into(), Value::Array(ratings));
            if let Some(oid) = c.learning_outcome_id {
                if let Some(guid) = self.rows.learning_outcome_guids.get(&oid) {
                    m.insert("outcome_id".into(), oid.into());
                    m.insert("vendor_guid".into(), opt(guid.clone()));
                }
            }
            out.push(Value::Object(m));
        }
        out
    }
}

/// Assignment JSON builds the assessment launch in the controller's
/// context, which can differ from the assignment course during a retry.
pub fn assessment_launch_url(origin: &str, course_id: i64, assignment_id: i64) -> String {
    let course = canvas_core::id::GlobalId(course_id).to_param();
    format!("{origin}/api/v1/courses/{course}/external_tools/sessionless_launch?assignment_id={assignment_id}&launch_type=assessment")
}

/// `Api::V1::AvailabilityStatus#calculate_availability_status(unlock_at, lock_at)`.
pub fn availability_status<T: Into<WideTime> + Copy>(
    unlock_at: Option<T>,
    lock_at: Option<T>,
    now: NaiveDateTime,
) -> Option<Value> {
    if let Some(u) = unlock_at.map(Into::into).filter(|u| *u > now.into()) {
        let mut m = Map::new();
        m.insert("status".into(), Value::String("pending".into()));
        m.insert("date".into(), time(Some(u)));
        Some(Value::Object(m))
    } else if lock_at.is_some_and(|l| l.into() < now.into()) {
        let mut m = Map::new();
        m.insert("status".into(), Value::String("closed".into()));
        m.insert("date".into(), Value::Null);
        Some(Value::Object(m))
    } else if let Some(l) = lock_at {
        let mut m = Map::new();
        m.insert("status".into(), Value::String("open".into()));
        m.insert("date".into(), time(Some(l)));
        Some(Value::Object(m))
    } else {
        None
    }
}

fn require_lockdown_browser(a: &adb::Assignment) -> bool {
    let Some(raw) = a.settings.as_deref() else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    v.get("lockdown_browser")
        .and_then(|lb| lb.get("require_lockdown_browser"))
        .and_then(|x| x.as_bool())
        .unwrap_or(false)
}

fn ruby_truncate(s: &str, max_chars: usize, omission: &str) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(omission.chars().count());
    let mut out: String = s.chars().take(keep).collect();
    out.push_str(omission);
    out
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn parse_iso_utc(s: &str) -> Option<WideTime> {
    // Invert the UTC strings emitted by time(), including signed years.
    let (year, rest) = s.split_at_checked(s.len().checked_sub("-01-01T00:00:00Z".len())?)?;
    let year = year.parse().ok()?;
    let clock = WideTime::clock_year(year);
    let representative = NaiveDateTime::parse_from_str(&format!("{clock:+05}{rest}"), "%Y-%m-%dT%H:%M:%SZ").ok()?;
    Some(WideTime { year, representative })
}

pub(crate) fn simple_val_to_json(v: SimpleVal) -> Value {
    match v {
        SimpleVal::Null => Value::Null,
        SimpleVal::Bool(b) => Value::Bool(b),
        SimpleVal::Int(n) => Value::Number(n.into()),
        SimpleVal::Float(f) => serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number),
        SimpleVal::Str(s) => Value::String(s),
        SimpleVal::Array(a) => Value::Array(a.into_iter().map(simple_val_to_json).collect()),
        SimpleVal::Map(pairs) => {
            let mut m = Map::new();
            for (k, v) in pairs {
                m.insert(k, simple_val_to_json(v));
            }
            Value::Object(m)
        }
    }
}

pub(crate) fn yaml_hash_to_json_value(raw: Option<&str>) -> Result<Value, ProjectionError> {
    crate::stored_hash("integration_data", raw).map(Value::Object)
}
